use git_engine::staged_directory_removal::{SnapshotEntry, SnapshotKind};
#[cfg(unix)]
use git_engine::staged_directory_removal::{
    remove_snapshot_directory, remove_snapshot_directory_with,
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

#[cfg(unix)]
const APPLEDOUBLE_METADATA: &str = "._notes";
#[cfg(unix)]
const TEST_QUARANTINE_RECORD: &str = "snapshot-quarantine-record";
#[cfg(unix)]
const TEST_JOURNAL_POINTER_PREFIX: &str = "gitvane-merge-cleanup-journal-";
#[cfg(unix)]
const TEST_STAGING_INTENT_PREFIX: &str = "gitvane-merge-cleanup-intent-";
#[cfg(unix)]
const TEST_PENDING_QUARANTINE_NAME: &str = "gitvane-staged-prune-0123456789abcdef0123456789abcdef";

#[cfg(unix)]
fn create_registered_cleanup_checkout(repo: &git2::Repository, checkout: &std::path::Path) {
    let workdir = repo.workdir().expect("repository workdir");
    std::fs::write(workdir.join("tracked"), b"tracked").expect("tracked file");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("tracked")).expect("stage tracked file");
    let tree_id = index.write_tree().expect("tree ID");
    let tree = repo.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    let tip = repo
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let commit = repo.find_commit(tip).expect("commit");
    let branch = repo.branch("feature", &commit, false).expect("feature branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree("feature", checkout, Some(&options)).expect("registered checkout");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_staging_created_before_pointer_publish() {
    use git_engine::MergeCleanupMovePhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("checkout");
    std::fs::write(checkout.join("tracked"), b"tracked").expect("tracked file");
    let mut staging = None;
    let result = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |phase, path| {
            if phase == MergeCleanupMovePhase::StagingCreated {
                staging = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(shared_errors::Error::Git { .. })));
    let staging = staging.expect("created staging path");
    let staging_root = staging.parent().expect("staging root");
    let journal = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let name = staging.file_name().expect("staging name").to_string_lossy();
    let pointer = repo.commondir().join(format!("{TEST_JOURNAL_POINTER_PREFIX}{name}.json"));
    let intent = repo.commondir().join(format!("{TEST_STAGING_INTENT_PREFIX}{name}.json"));
    assert!(staging.is_dir());
    assert!(intent.is_file());
    assert!(!pointer.exists());
    assert!(!journal.exists());
    std::fs::write(staging.join(".DS_Store"), b"finder").expect("Finder metadata");
    let temporary = repo.commondir().join(".tmp-unpublished-merge-cleanup-pointer");
    std::fs::write(&temporary, b"{").expect("truncated pointer temporary");
    std::fs::File::open(&temporary)
        .expect("pointer temporary")
        .sync_all()
        .expect("sync pointer temporary");
    std::fs::File::open(repo.commondir())
        .expect("common directory")
        .sync_all()
        .expect("sync common directory");

    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay created staging");

    assert!(checkout.join("tracked").is_file());
    assert!(!staging.exists());
    assert!(!staging_root.exists());
    assert!(!intent.exists());
    assert!(!pointer.exists());
    assert!(temporary.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_finishes_owned_record_and_preserves_unknown_staging_root_entry() {
    use git_engine::MergeCleanupMovePhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    create_registered_cleanup_checkout(&repo, &checkout);
    let mut staging = None;
    let result = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |phase, path| {
            if phase == MergeCleanupMovePhase::Recorded {
                staging = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    assert!(matches!(result, Err(shared_errors::Error::Git { .. })));
    let staging = staging.expect("recorded staging path");
    let staging_root = staging.parent().expect("staging root");
    let name = staging.file_name().expect("staging name").to_string_lossy();
    let pointer = repo.commondir().join(format!("{TEST_JOURNAL_POINTER_PREFIX}{name}.json"));
    let intent = repo.commondir().join(format!("{TEST_STAGING_INTENT_PREFIX}{name}.json"));
    let unknown = staging_root.join("unrelated");
    std::fs::write(&unknown, b"keep").expect("unrelated entry");

    let first = git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("owned recovery completes independently of unknown root entry");
    assert_eq!(first.cleanup_recovery.len(), 1);
    assert_eq!(first.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert_eq!(std::fs::read(&unknown).expect("unrelated entry preserved"), b"keep");
    assert!(!pointer.exists());
    assert!(!intent.exists());
    assert!(checkout.join("tracked").is_file());
}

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

#[cfg(unix)]
struct LinkedReplayFixture {
    _repository_root: tempfile::TempDir,
    _checkout_root: tempfile::TempDir,
    repo: git2::Repository,
    checkout: std::path::PathBuf,
    recovery: std::path::PathBuf,
    quarantine: Option<std::path::PathBuf>,
    staging: std::path::PathBuf,
    backup_staging: std::path::PathBuf,
    record: std::path::PathBuf,
    pointer: std::path::PathBuf,
}

#[cfg(unix)]
struct DetachedReplayFixture {
    _repository_root: tempfile::TempDir,
    _checkout_root: tempfile::TempDir,
    repo: git2::Repository,
    checkout: std::path::PathBuf,
    staged: std::path::PathBuf,
    staging: std::path::PathBuf,
    record: std::path::PathBuf,
    pointer: std::path::PathBuf,
}

#[cfg(unix)]
fn detached_replay_fixture() -> DetachedReplayFixture {
    let repository_root = tempfile::tempdir().expect("repository root");
    let checkout_root = tempfile::tempdir().expect("checkout root");
    let repo_path = repository_root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    std::fs::write(repo_path.join("tracked"), b"tracked").expect("tracked file");
    let checkout = checkout_root.path().join("linked");
    let tip = {
        let mut index = repo.index().expect("index");
        index.add_path(std::path::Path::new("tracked")).expect("stage tracked file");
        let tree_id = index.write_tree().expect("tree ID");
        let tree = repo.find_tree(tree_id).expect("tree");
        let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
        let tip = repo
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .expect("initial commit");
        let commit = repo.find_commit(tip).expect("commit");
        let branch = repo.branch("feature", &commit, false).expect("feature branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repo.worktree("feature", &checkout, Some(&options)).expect("linked worktree");
        tip
    };
    let mut linked = git2::Repository::open(&checkout).expect("linked repository");
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage linked checkout");
    linked.set_workdir(&staged, false).expect("set staged workdir");
    linked.set_head_detached(tip).expect("detach HEAD");
    assert!(!linked.head().expect("detached HEAD").is_branch());
    let staging = staged.parent().expect("staging directory").to_path_buf();
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let pointer = repo.commondir().join(format!(
        "{TEST_JOURNAL_POINTER_PREFIX}{}.json",
        staging.file_name().expect("staging name").to_string_lossy()
    ));
    DetachedReplayFixture {
        _repository_root: repository_root,
        _checkout_root: checkout_root,
        repo,
        checkout,
        staged,
        staging,
        record,
        pointer,
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_cleans_partial_backup_copy() {
    use std::os::unix::fs::MetadataExt;

    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged)
        .expect("staged repository")
        .set_head("refs/heads/feature")
        .expect("registered branch");
    let backup_staging = tempfile::Builder::new()
        .prefix("gitvane-merge-cleanup-")
        .tempdir_in(fixture.staging.parent().expect("staging root"))
        .expect("backup staging")
        .keep();
    let backup = backup_staging.join("recovery");
    std::fs::create_dir(&backup).expect("partial backup directory");
    std::fs::write(backup.join("tracked"), b"partial").expect("partial backup file");
    let metadata = std::fs::symlink_metadata(&backup_staging).expect("backup staging metadata");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
            .expect("parse journal");
    record["backup"] = serde_json::json!({
        "path": backup.clone(),
        "identity": null,
        "directory_identity": [metadata.dev(), metadata.ino()],
        "snapshot": null,
    });
    std::fs::write(&fixture.record, serde_json::to_vec(&record).expect("journal bytes"))
        .expect("write interrupted backup journal");
    std::fs::File::open(&fixture.record).expect("journal file").sync_all().expect("sync journal");
    std::fs::File::open(fixture.staging.parent().expect("staging root"))
        .expect("staging root")
        .sync_all()
        .expect("sync staging root");
    let late = backup.join("late");
    std::fs::write(&late, b"late file").expect("late backup child");
    let path = fixture.repo.workdir().expect("workdir").to_str().expect("repository path");

    let first = git_engine::prune_worktrees(path);
    assert_recovery_requires_attention(&first.expect("independent recovery outcomes"));
    assert_eq!(std::fs::read(&late).expect("late child retained"), b"late file");
    assert!(fixture.record.is_file());
    std::fs::remove_file(late).expect("remove late child");
    git_engine::prune_worktrees(path).expect("replay partial backup");

    let linked = git2::Repository::open(&fixture.checkout).expect("restored linked repository");
    assert_eq!(linked.head().expect("branch HEAD").name(), Ok("refs/heads/feature"));
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!fixture.staged.exists());
    assert!(!backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
}

#[cfg(unix)]
fn linked_replay_fixture() -> LinkedReplayFixture {
    linked_replay_fixture_with_interruption(false)
}

#[cfg(unix)]
fn linked_replay_fixture_with_interruption(interrupt: bool) -> LinkedReplayFixture {
    let repository_root = tempfile::tempdir().expect("repository root");
    let checkout_root = tempfile::tempdir().expect("separate checkout root");
    let repo_path = repository_root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    std::fs::write(repo_path.join("tracked"), b"tracked").expect("tracked file");
    let checkout = checkout_root.path().join("linked");
    {
        let mut index = repo.index().expect("index");
        index.add_path(std::path::Path::new("tracked")).expect("stage tracked file");
        let tree_id = index.write_tree().expect("tree ID");
        let tree = repo.find_tree(tree_id).expect("tree");
        let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
        let commit_id = repo
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .expect("initial commit");
        let commit = repo.find_commit(commit_id).expect("commit");
        let branch = repo.branch("feature", &commit, false).expect("feature branch");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repo.worktree("feature", &checkout, Some(&options)).expect("linked worktree");
    }
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage linked checkout");
    let staging = staged.parent().expect("staging directory").to_path_buf();
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let pointer = repo.commondir().join(format!(
        "{TEST_JOURNAL_POINTER_PREFIX}{}.json",
        staging.file_name().expect("staging name").to_string_lossy()
    ));
    assert!(pointer.is_file());
    let backup_staging = tempfile::Builder::new()
        .prefix("gitvane-merge-cleanup-")
        .tempdir_in(staging.parent().expect("staging root"))
        .expect("backup staging")
        .keep();
    let backup = backup_staging.join("recovery");
    std::fs::create_dir(&backup).expect("backup checkout");
    std::fs::copy(staged.join(".git"), backup.join(".git")).expect("backup gitlink");
    std::fs::copy(staged.join("tracked"), backup.join("tracked")).expect("backup tracked file");
    let recovery = git_engine::move_merge_cleanup_recovery_with(&staged, &backup, |_, _| Ok(()))
        .expect("move staged checkout to recovery");
    let mut entries = [
        SnapshotEntry::new(".git".into(), SnapshotKind::File),
        SnapshotEntry::new("tracked".into(), SnapshotKind::File),
    ];
    record_entries(&recovery, &mut entries);
    let mut quarantine = None;
    let removal = git_engine::remove_merge_cleanup_snapshot_with(
        &recovery,
        Some(&backup),
        &entries,
        |phase, path| {
            if interrupt
                && matches!(
                    phase,
                    git_engine::staged_directory_removal::SnapshotRemovalPhase::Recorded
                )
            {
                quarantine = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    if interrupt {
        assert!(matches!(removal, Err(error) if error.kind() == std::io::ErrorKind::Interrupted));
    } else {
        removal.expect("remove staged snapshot");
    }
    assert!(!checkout.exists());
    assert!(record.is_file());
    assert!(backup.join("tracked").is_file());
    LinkedReplayFixture {
        _repository_root: repository_root,
        _checkout_root: checkout_root,
        repo,
        checkout,
        recovery,
        quarantine,
        staging,
        backup_staging,
        record,
        pointer,
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_restores_backup_before_branch_deletion() {
    let fixture = linked_replay_fixture();
    git_engine::prune_worktrees(fixture.repo.workdir().expect("workdir").to_str().expect("path"))
        .expect("replay before branch deletion");
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(fixture.checkout.join(".git").is_file());
    assert!(!fixture.backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
    assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_restores_backup_after_staging_removed_before_branch_deletion() {
    let fixture = linked_replay_fixture();
    std::fs::remove_dir(&fixture.staging).expect("remove empty staging before branch deletion");
    std::fs::File::open(fixture.staging.parent().expect("staging root"))
        .expect("staging root")
        .sync_all()
        .expect("sync staging root");
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
    assert!(fixture.backup_staging.join("recovery/tracked").is_file());
    assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());

    git_engine::prune_worktrees(fixture.repo.workdir().expect("workdir").to_str().expect("path"))
        .expect("replay after staging removal");

    assert!(fixture.checkout.join("tracked").is_file());
    assert!(fixture.checkout.join(".git").is_file());
    assert!(!fixture.backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
    assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_preserves_late_child_after_backup_restore() {
    let fixture = linked_replay_fixture_with_interruption(true);
    let quarantine = fixture.quarantine.as_ref().expect("recorded quarantine");
    let late = fixture.recovery.join("late");
    std::fs::write(&late, b"late file").expect("late child");

    let replay = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("repository path"),
    );

    assert_recovery_requires_attention(&replay.expect("independent recovery outcomes"));
    assert!(fixture.checkout.join("tracked").is_file());
    assert_eq!(std::fs::read(&late).expect("late child retained"), b"late file");
    assert!(fixture.record.is_file());
    assert!(quarantine.is_dir());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_preserves_child_added_to_backup_after_snapshot() {
    let fixture = linked_replay_fixture();
    let registration = fixture.repo.find_worktree("feature").expect("registration");
    registration.prune(None).expect("prune registration");
    fixture
        .repo
        .find_branch("feature", git2::BranchType::Local)
        .expect("feature branch")
        .delete()
        .expect("delete feature branch");
    let late = fixture.backup_staging.join("recovery/late");
    std::fs::write(&late, b"late file").expect("late backup child");

    let replay = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("repository path"),
    );

    assert_recovery_requires_attention(&replay.expect("independent recovery outcomes"));
    assert_eq!(std::fs::read(&late).expect("late backup child retained"), b"late file");
    assert!(fixture.record.is_file());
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
fn replay_merge_cleanup_after_phase(
    interrupted_phase: git_engine::staged_directory_removal::SnapshotRemovalPhase,
) {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("checkout");
    std::fs::write(checkout.join("tracked"), b"tracked").expect("tracked file");
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage checkout");
    let staging = staged.parent().expect("staging").to_path_buf();
    let recovery = staging.join("recovery");
    std::fs::rename(&staged, &recovery).expect("recovery checkout");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let mut quarantine = None;

    let result =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, path| {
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
fn merge_cleanup_replays_record_after_root_rename() {
    replay_merge_cleanup_after_phase(
        git_engine::staged_directory_removal::SnapshotRemovalPhase::RootMoved,
    );
}

#[cfg(unix)]
struct VanishedQuarantineFixture {
    _root: tempfile::TempDir,
    repo_path: std::path::PathBuf,
    checkout: std::path::PathBuf,
    staging: std::path::PathBuf,
    recovery: std::path::PathBuf,
    record: std::path::PathBuf,
    quarantine: std::path::PathBuf,
}

#[cfg(unix)]
const FINDER_METADATA: &str = ".DS_Store";
#[cfg(unix)]
const TRACKED_FILE: &str = "tracked";
#[cfg(unix)]
const TRACKED_BYTES: &[u8] = b"tracked";
#[cfg(unix)]
const FINDER_RECORDED_BYTES: &[u8] = b"recorded finder metadata";
#[cfg(unix)]
const FINDER_REWRITTEN_BYTES: &[u8] = b"finder rewrote this metadata file after the snapshot";

#[cfg(unix)]
fn vanished_quarantine_fixture() -> VanishedQuarantineFixture {
    vanished_quarantine_fixture_over(&[], &[(TRACKED_FILE, TRACKED_BYTES)])
}

#[cfg(unix)]
fn vanished_quarantine_fixture_with(finder_drift: bool) -> VanishedQuarantineFixture {
    if !finder_drift {
        return vanished_quarantine_fixture();
    }
    let fixture = vanished_quarantine_fixture_over(
        &[],
        &[(TRACKED_FILE, TRACKED_BYTES), (FINDER_METADATA, FINDER_RECORDED_BYTES)],
    );
    std::fs::write(fixture.recovery.join(FINDER_METADATA), FINDER_REWRITTEN_BYTES)
        .expect("finder rewrites recorded metadata file");
    std::fs::write(fixture.staging.join(FINDER_METADATA), FINDER_REWRITTEN_BYTES)
        .expect("finder metadata beside the recovery checkout");
    fixture
}

#[cfg(unix)]
fn vanished_quarantine_fixture_over(
    directories: &[&str],
    files: &[(&str, &[u8])],
) -> VanishedQuarantineFixture {
    let fixture = recorded_quarantine_fixture_over(directories, files);
    std::fs::remove_dir(&fixture.quarantine).expect("vanish recorded quarantine");
    fixture
}

#[cfg(unix)]
fn recorded_quarantine_fixture_over(
    directories: &[&str],
    files: &[(&str, &[u8])],
) -> VanishedQuarantineFixture {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("checkout");
    for directory in directories {
        std::fs::create_dir(checkout.join(directory)).expect("recorded directory");
    }
    for (name, bytes) in files {
        std::fs::write(checkout.join(name), bytes).expect("recorded file");
    }
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage checkout");
    let staging = staged.parent().expect("staging").to_path_buf();
    let recovery = staging.join("recovery");
    std::fs::rename(&staged, &recovery).expect("recovery checkout");
    let mut entries = directories
        .iter()
        .map(|directory| SnapshotEntry::new((*directory).into(), SnapshotKind::Directory))
        .chain(files.iter().map(|(name, _)| SnapshotEntry::new((*name).into(), SnapshotKind::File)))
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), directories.len() + files.len());
    record_entries(&recovery, &mut entries);
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let mut quarantine = None;
    let result =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, path| {
            if matches!(phase, SnapshotRemovalPhase::Recorded) {
                quarantine = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::Interrupted));
    let quarantine = quarantine.expect("recorded quarantine");
    assert!(quarantine.is_dir());
    assert!(recovery.is_dir());
    VanishedQuarantineFixture {
        _root: root,
        repo_path,
        checkout,
        staging,
        recovery,
        record,
        quarantine,
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_with_vanished_quarantine_preserves_unrecorded_child() {
    let fixture = vanished_quarantine_fixture();
    let late = fixture.recovery.join("late-file");
    std::fs::write(&late, b"keep").expect("unrecorded child");

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    assert!(fixture.record.is_file());
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_completes_when_quarantine_is_gone_and_finder_metadata_drifted() {
    let fixture = vanished_quarantine_fixture_with(true);
    assert!(fixture.record.is_file());
    assert!(fixture.recovery.join(FINDER_METADATA).is_file());
    assert!(fixture.staging.join(FINDER_METADATA).is_file());
    let repository = fixture.repo_path.to_str().expect("repository path");

    let first = git_engine::prune_worktrees(repository).expect("replay completes");

    assert!(!first.cleanup_recovery.is_empty(), "runtime recovery population");
    assert!(
        first
            .cleanup_recovery
            .iter()
            .all(|outcome| outcome.status == shared_types::StagedPathStatus::Completed),
        "{:?}",
        first.cleanup_recovery
    );
    assert!(!fixture.checkout.exists());
    assert!(!fixture.recovery.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.staging.exists());

    let second = git_engine::prune_worktrees(repository).expect("second replay is clean");
    assert!(second.cleanup_recovery.is_empty(), "{:?}", second.cleanup_recovery);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_preserves_child_added_after_recorded_snapshot_phase() {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("checkout");
    std::fs::write(checkout.join("tracked"), b"tracked").expect("tracked file");
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage checkout");
    let staging = staged.parent().expect("staging").to_path_buf();
    let recovery = staging.join("recovery");
    std::fs::rename(&staged, &recovery).expect("recovery checkout");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let mut quarantine = None;
    let interrupted =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, path| {
            if matches!(phase, SnapshotRemovalPhase::Recorded) {
                quarantine = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    assert!(matches!(interrupted, Err(error) if error.kind() == std::io::ErrorKind::Interrupted));
    let quarantine = quarantine.expect("recorded quarantine");
    let late = recovery.join("late");
    std::fs::write(&late, b"late file").expect("late file");

    let replay = git_engine::prune_worktrees(repo_path.to_str().expect("repository path"));

    assert_recovery_requires_attention(&replay.expect("independent recovery outcomes"));
    assert_eq!(std::fs::read(&late).expect("late child retained"), b"late file");
    assert!(record.is_file());
    assert!(quarantine.is_dir());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_record_after_checkout_move() {
    use git_engine::MergeCleanupMovePhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    create_registered_cleanup_checkout(&repo, &checkout);
    let mut staging = None;
    let result = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |phase, path| {
            if phase == MergeCleanupMovePhase::Moved {
                staging = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    assert!(result.is_err());
    let staging = staging.expect("moved stage");
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    assert!(!checkout.exists());
    assert!(staging.join("checkout").is_dir());
    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay checkout move");
    assert!(checkout.join("tracked").is_file());
    assert!(!staging.exists());
    assert!(!record.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_refuses_foreign_repository_identity_without_deletion() {
    use git_engine::MergeCleanupMovePhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_a_path = root.path().join("repo-a");
    let repo_b_path = root.path().join("repo-b");
    let repo_a = git2::Repository::init(&repo_a_path).expect("repository A");
    let repo_b = git2::Repository::init(&repo_b_path).expect("repository B");
    let checkout = root.path().join("checkout");
    create_registered_cleanup_checkout(&repo_a, &checkout);
    let mut staging = None;
    let result = git_engine::stage_merge_cleanup_worktree_with(
        &repo_a,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |phase, path| {
            if phase == MergeCleanupMovePhase::Moved {
                staging = Some(path.to_path_buf());
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        },
    );
    assert!(result.is_err());
    let staging = staging.expect("recorded staging");
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let original = std::fs::read(&record).expect("journal");
    let mut forged: serde_json::Value = serde_json::from_slice(&original).expect("journal JSON");
    forged["repository_identity"] =
        serde_json::json!(repo_b.commondir().canonicalize().expect("repository B identity"));
    std::fs::write(&record, serde_json::to_vec(&forged).expect("forged journal"))
        .expect("replace journal");

    let error = git_engine::prune_worktrees(repo_a_path.to_str().expect("repository A path"))
        .expect("independent recovery outcomes");
    assert_recovery_requires_attention(&error);
    assert!(staging.join("checkout/tracked").is_file());
    assert!(record.is_file());
    assert!(!checkout.exists());
    std::fs::write(&record, original).expect("restore journal");
    git_engine::prune_worktrees(repo_a_path.to_str().expect("repository A path"))
        .expect("replay owned record");
    assert!(checkout.join("tracked").is_file());
    assert!(!record.exists());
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
fn assert_recovery_requires_attention(result: &shared_types::WorktreePruneResult) {
    assert!(!result.cleanup_recovery.is_empty(), "runtime recovery population");
    let outcome = result
        .cleanup_recovery
        .iter()
        .find(|outcome| outcome.status == shared_types::StagedPathStatus::RequiresAttention)
        .expect("pending recovery outcome");
    assert_eq!(outcome.error_code.as_deref(), Some("merge_cleanup_recovery"));
    assert!(!outcome.detail.as_deref().expect("full recovery cause").is_empty());
    assert!(matches!(outcome.recovery_command.len(), 5 | 7));
    if outcome.recovery_command.len() == 7 {
        assert_eq!(outcome.recovery_command[5], "--abandon-cleanup");
        assert_eq!(outcome.recovery_command[6], outcome.path);
    }
}

#[cfg(unix)]
#[test]
fn stale_merge_cleanup_reports_typed_cause_and_reserves_only_affected_checkout() {
    use std::error::Error as _;
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal bytes"))
            .expect("valid journal");
    record["version"] = serde_json::json!(u8::MAX);
    std::fs::write(&fixture.record, serde_json::to_vec(&record).expect("stale record"))
        .expect("stale journal");
    let registrations = fixture.repo.worktrees().expect("registered worktrees");
    assert_eq!(registrations.len(), 1, "runtime registration population");
    let error = git_engine::remove_worktree(
        repo_path,
        fixture.checkout.to_str().expect("checkout path"),
        0,
    )
    .expect_err("pending recovery owns the missing checkout");
    assert!(
        matches!(&error, shared_errors::Error::MergeCleanupRecovery { path, .. } if path == &fixture.pointer)
    );
    let mut causes: Vec<&dyn std::error::Error> = vec![&error];
    let mut cause = error.source();
    while let Some(source) = cause {
        causes.push(source);
        cause = source.source();
    }
    assert!(causes.len() >= 3, "runtime cause-chain population");
    assert!(causes.iter().any(|source| matches!(
        source.downcast_ref::<shared_errors::Error>(),
        Some(shared_errors::Error::MergeCleanupValidation { path, check })
            if path == &fixture.record && check.to_string().contains("version")
    )));
    let detail = error.to_string();
    assert!(detail.contains(fixture.record.to_str().expect("journal path")), "{detail}");
    assert!(detail.contains("version"), "{detail}");
    assert!(!detail.ends_with(": invalid data"), "{detail}");
    let pruned = git_engine::prune_worktrees(repo_path).expect("scoped recovery outcome");
    assert_recovery_requires_attention(&pruned);
    assert!(pruned.pruned_registrations.is_empty());
    assert_eq!(fixture.repo.worktrees().expect("reserved registration").len(), registrations.len());
    let unrelated = fixture._repository_root.path().join("unrelated");
    let commit = fixture.repo.head().expect("HEAD").peel_to_commit().expect("HEAD commit");
    let branch = fixture.repo.branch("unrelated", &commit, false).expect("unrelated branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree("unrelated", &unrelated, Some(&options)).expect("unrelated worktree");
    assert_eq!(fixture.repo.worktrees().expect("two registrations").len(), 2);
    let removed =
        git_engine::remove_worktree(repo_path, unrelated.to_str().expect("unrelated path"), 0)
            .expect("unrelated removal succeeds");
    assert_eq!(removed.cleanup_recovery.len(), 1);
    assert_eq!(
        removed.cleanup_recovery[0].status,
        shared_types::StagedPathStatus::RequiresAttention
    );
    assert!(!unrelated.exists());
    assert!(fixture.staged.join("tracked").is_file());
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
}

#[cfg(unix)]
fn assert_cleanup_recovery_cause(
    error: &shared_errors::Error,
    path: &std::path::Path,
    check: &str,
    json: bool,
) {
    use std::error::Error as _;

    let mut causes: Vec<&dyn std::error::Error> = vec![error];
    let mut cause = error.source();
    while let Some(source) = cause {
        causes.push(source);
        cause = source.source();
    }
    assert!(causes.len() >= 3, "runtime recovery cause population");
    assert!(causes.iter().any(|source| matches!(
        source.downcast_ref::<shared_errors::Error>(),
        Some(shared_errors::Error::MergeCleanupRecovery { path: actual, check: actual_check, .. })
            if actual == path && actual_check.to_string() == check
    )), "{error}");
    if json {
        assert!(causes.iter().any(|source| source.is::<serde_json::Error>()));
    } else {
        assert!(causes.iter().any(|source| source.is::<std::io::Error>()));
    }
    let detail = error.to_string();
    assert!(detail.contains(path.to_str().expect("diagnostic path")), "{detail}");
    assert!(detail.contains(check), "{detail}");
}

#[cfg(unix)]
#[test]
fn corrupt_cleanup_json_preserves_missing_checkout_and_reports_decode_cause() {
    const JSON_DECODE: &str = "cleanup record JSON decoding";
    let mut checked = 0;
    for corrupt_pointer in [true, false] {
        let fixture = detached_replay_fixture();
        let corrupt = if corrupt_pointer { &fixture.pointer } else { &fixture.record };
        std::fs::write(corrupt, b"{").expect("corrupt cleanup JSON");
        let population = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(population, 1);
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let error = git_engine::remove_worktree(
            repo_path,
            fixture.checkout.to_str().expect("checkout path"),
            0,
        )
        .expect_err("corrupt journal reserves missing checkout");
        assert_cleanup_recovery_cause(&error, corrupt, JSON_DECODE, true);
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("retained file"),
            b"tracked"
        );
        assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
        assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), population);
        let result = git_engine::prune_worktrees(repo_path).expect("scoped recovery outcomes");
        assert_recovery_requires_attention(&result);
        assert!(result.pruned_registrations.is_empty());
        assert_eq!(std::fs::read(corrupt).expect("corrupt record unchanged"), b"{");
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[cfg(unix)]
#[test]
fn forged_current_cleanup_scope_never_releases_the_real_checkout() {
    let mut checked = 0;
    for corrupt_pointer in [true, false] {
        let fixture = detached_replay_fixture();
        if corrupt_pointer {
            std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
        }
        let mut journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                .expect("JSON");
        journal["checkout"] = serde_json::json!(fixture._checkout_root.path().join("forged"));
        journal["branch_ref"] = serde_json::json!("refs/heads/forged");
        if !corrupt_pointer {
            journal["quarantine"] = serde_json::json!({
                "path": fixture.staging.parent().expect("staging root").join("outside"),
                "staged": journal["checkout_identity"],
                "quarantine": journal["staging_identity"],
            });
        }
        std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("forged JSON"))
            .expect("forged journal");
        let population = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(population, 1);
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let error =
            git_engine::remove_worktree(repo_path, fixture.checkout.to_str().expect("path"), 0)
                .expect_err("forged supported-version scope is not ownership proof");
        assert!(matches!(error, shared_errors::Error::MergeCleanupRecovery { .. }));
        let pruned = git_engine::prune_worktrees(repo_path).expect("report independent failures");
        assert_recovery_requires_attention(&pruned);
        assert!(pruned.pruned_registrations.is_empty());
        assert_eq!(pruned.cleanup_recovery.len(), 1, "one combined outcome per journal");
        assert!(pruned.cleanup_recovery.iter().any(|outcome| {
            outcome.detail.as_ref().is_some_and(|detail| detail.contains("ownership discovery"))
        }));
        assert_eq!(fixture.repo.worktrees().expect("reserved registration").len(), population);
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("preserved file"),
            b"tracked"
        );
        assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[cfg(unix)]
fn assert_valid_journal_scope_forgery_is_refused(
    repo: &git2::Repository,
    checkout: &std::path::Path,
    source: &std::path::Path,
    record: &std::path::Path,
    pointer: &std::path::Path,
) {
    let original = std::fs::read(record).expect("valid journal");
    let original_json: serde_json::Value = serde_json::from_slice(&original).expect("journal JSON");
    let registered_checkout =
        std::path::PathBuf::from(original_json["checkout"].as_str().expect("checkout"));
    let forged_checkout = registered_checkout.parent().expect("checkout parent").join("forged");
    assert!(!forged_checkout.exists());
    let original_pointer = std::fs::read(pointer).expect("valid pointer");
    let linked = git2::Repository::open(source).expect("source repository");
    let head_path = linked.path().join("HEAD");
    let head = std::fs::read(&head_path).expect("registered HEAD");
    let gitlink = std::fs::read(source.join(".git")).expect("gitlink");
    let commit = linked.head().expect("HEAD").peel_to_commit().expect("commit");
    let commit = repo.find_commit(commit.id()).expect("repository-owned commit");
    repo.branch("unrelated", &commit, false).expect("other local branch at same tip");
    let population = repo.worktrees().expect("registered worktrees").len();
    assert_eq!(population, 1);
    let repo_path = repo.workdir().expect("workdir").to_str().expect("path");
    for (forge_checkout, forge_branch) in [(true, false), (false, true), (true, true)] {
        let mut journal = original_json.clone();
        if forge_checkout {
            journal["checkout"] = serde_json::json!(forged_checkout);
        }
        if forge_branch {
            journal["branch_ref"] = serde_json::json!("refs/heads/unrelated");
        }
        assert_eq!(journal["version"], original_json["version"]);
        let bytes = serde_json::to_vec(&journal).expect("forged journal JSON");
        std::fs::write(record, &bytes).expect("forge only scope fields");
        let result = git_engine::prune_worktrees(repo_path).expect("independent recovery outcome");
        assert_recovery_requires_attention(&result);
        assert!(result.pruned_registrations.is_empty());
        let outcome = &result.cleanup_recovery[0];
        let check = if forge_checkout {
            "cleanup checkout matches its worktree registration"
        } else {
            "cleanup branch matches its registered checkout HEAD"
        };
        assert!(outcome.detail.as_ref().expect("typed diagnostic").contains(check));
        assert_eq!(repo.worktrees().expect("retained registrations").len(), population);
        assert!(!checkout.exists());
        assert!(!forged_checkout.exists());
        assert_eq!(std::fs::read(&head_path).expect("unchanged HEAD"), head);
        assert_eq!(std::fs::read(source.join(".git")).expect("unchanged gitlink"), gitlink);
        assert_eq!(std::fs::read(source.join("tracked")).expect("preserved checkout"), b"tracked");
        assert_eq!(std::fs::read(record).expect("unchanged journal"), bytes);
        assert_eq!(std::fs::read(pointer).expect("unchanged pointer"), original_pointer);
        assert_eq!(
            repo.find_branch("unrelated", git2::BranchType::Local)
                .expect("unrelated branch")
                .get()
                .target(),
            Some(commit.id())
        );
    }
    std::fs::write(record, original).expect("repair journal");
    let retry = git_engine::prune_worktrees(repo_path).expect("replay original bound journal");
    assert_eq!(retry.cleanup_recovery.len(), 1);
    assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(checkout.join("tracked").is_file());
    let restored = git2::Repository::open(checkout).expect("restored registered checkout");
    assert_eq!(restored.head().expect("HEAD").name(), Ok("refs/heads/feature"));
    assert!(!record.exists());
    assert!(!pointer.exists());
}

#[cfg(unix)]
#[test]
fn valid_merge_cleanup_journal_binds_checkout_and_branch_before_replay() {
    use std::os::unix::fs::MetadataExt;

    for phase in ["checkout", "recovery", "pending-quarantine"] {
        let fixture = detached_replay_fixture();
        git2::Repository::open(&fixture.staged)
            .expect("staged repository")
            .set_head("refs/heads/feature")
            .expect("registered branch");
        let source = if phase == "checkout" {
            fixture.staged.clone()
        } else {
            let recovery = fixture.staging.join("recovery");
            std::fs::rename(&fixture.staged, &recovery).expect("move to recovery");
            recovery
        };
        let quarantine = fixture.staging.join(TEST_PENDING_QUARANTINE_NAME);
        if phase == "pending-quarantine" {
            let mut journal: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                    .expect("JSON");
            let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
            record_entries(&source, &mut entries);
            let metadata = std::fs::metadata(&source).expect("source identity");
            journal["snapshot"] = serde_json::to_value(&entries).expect("snapshot");
            journal["quarantine"] = serde_json::json!({
                "path": quarantine,
                "staged": [metadata.dev(), metadata.ino()],
                "quarantine": [0, 0],
            });
            std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("journal JSON"))
                .expect("pending journal");
            std::fs::create_dir(&quarantine).expect("pending quarantine");
            std::fs::write(quarantine.join(".DS_Store"), b"finder").expect("Finder file");
        }
        assert_valid_journal_scope_forgery_is_refused(
            &fixture.repo,
            &fixture.checkout,
            &source,
            &fixture.record,
            &fixture.pointer,
        );
        assert!(!quarantine.exists());
    }
}

#[cfg(unix)]
#[test]
fn valid_merge_cleanup_backup_binds_checkout_and_branch_before_restore() {
    for staging_removed in [false, true] {
        let fixture = linked_replay_fixture();
        if staging_removed {
            std::fs::remove_dir(&fixture.staging).expect("staging already removed");
        }
        assert_valid_journal_scope_forgery_is_refused(
            &fixture.repo,
            &fixture.checkout,
            &fixture.backup_staging.join("recovery"),
            &fixture.record,
            &fixture.pointer,
        );
        assert!(!fixture.backup_staging.exists());
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_forged_absent_branch_cannot_discard_registered_backup() {
    let fixture = linked_replay_fixture();
    let backup = fixture.backup_staging.join("recovery");
    let original = std::fs::read(&fixture.record).expect("journal");
    let pointer = std::fs::read(&fixture.pointer).expect("pointer");
    let linked = git2::Repository::open(&backup).expect("backup repository");
    let head_path = linked.path().join("HEAD");
    let head = std::fs::read(&head_path).expect("HEAD");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 1);
    let mut journal: serde_json::Value = serde_json::from_slice(&original).expect("JSON");
    let checkout = std::path::PathBuf::from(journal["checkout"].as_str().expect("checkout"));
    let forged = checkout.parent().expect("parent").join("forged");
    journal["checkout"] = serde_json::json!(forged);
    journal["branch_ref"] = serde_json::json!("refs/heads/absent");
    assert!(fixture.repo.find_reference("refs/heads/absent").is_err());
    let bytes = serde_json::to_vec(&journal).expect("forged journal");
    std::fs::write(&fixture.record, &bytes).expect("scope replacement");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repo_path).expect("recovery outcome");
    assert_recovery_requires_attention(&result);
    assert!(
        result.cleanup_recovery[0]
            .detail
            .as_ref()
            .expect("detail")
            .contains("backup worktree registration was pruned")
    );
    assert!(result.pruned_registrations.is_empty());
    assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), population);
    assert!(!forged.exists());
    assert!(!fixture.checkout.exists());
    assert_eq!(std::fs::read(&head_path).expect("retained HEAD"), head);
    assert_eq!(std::fs::read(backup.join("tracked")).expect("retained backup"), b"tracked");
    assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), bytes);
    assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), pointer);
    std::fs::write(&fixture.record, original).expect("repair journal");
    let retry = git_engine::prune_worktrees(repo_path).expect("bound recovery retry");
    assert_eq!(retry.cleanup_recovery.len(), 1);
    assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(fixture.checkout.join("tracked").is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_retries_partially_removed_backup_after_registration_prune() {
    for phase in ["data-removed", "parent-removed", "gitlink-removed", "directory-removed"] {
        let fixture = linked_replay_fixture();
        let population = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(population, 1);
        fixture
            .repo
            .find_worktree("feature")
            .expect("registration")
            .prune(None)
            .expect("prune registration");
        fixture
            .repo
            .find_branch("feature", git2::BranchType::Local)
            .expect("branch")
            .delete()
            .expect("delete branch");
        let backup = fixture.backup_staging.join("recovery");
        if phase == "parent-removed" {
            std::fs::create_dir(backup.join("nested")).expect("backup parent");
            std::fs::write(backup.join("nested/file"), b"nested").expect("backup child");
            let mut journal: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                    .expect("JSON");
            let mut entries: Vec<SnapshotEntry> =
                serde_json::from_value(journal["backup"]["snapshot"].clone()).expect("snapshot");
            entries.push(SnapshotEntry::new("nested".into(), SnapshotKind::Directory));
            entries.push(SnapshotEntry::new("nested/file".into(), SnapshotKind::File));
            record_entries(&backup, &mut entries);
            journal["backup"]["snapshot"] = serde_json::to_value(entries).expect("snapshot");
            std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("JSON"))
                .expect("journal");
            std::fs::remove_dir_all(backup.join("nested")).expect("backup parent already removed");
        }
        std::fs::remove_file(backup.join("tracked")).expect("backup data already removed");
        if phase != "data-removed" {
            std::fs::remove_file(backup.join(".git")).expect("gitlink removed last");
        }
        if phase == "directory-removed" {
            std::fs::remove_dir(&backup).expect("backup root already removed");
        }
        let result = git_engine::prune_worktrees(
            fixture.repo.workdir().expect("workdir").to_str().expect("path"),
        )
        .expect("finish interrupted backup cleanup");
        assert_eq!(result.cleanup_recovery.len(), 1);
        assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert_eq!(
            fixture.repo.worktrees().expect("remaining registrations").len(),
            population - 1
        );
        assert!(!fixture.checkout.exists());
        assert!(!fixture.backup_staging.exists());
        assert!(!fixture.staging.exists());
        assert!(!fixture.record.exists());
        assert!(!fixture.pointer.exists());
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_completes_when_checkout_registration_and_branch_are_gone_without_quarantine() {
    let fixture = linked_replay_fixture_with_interruption(true);
    if let Some(quarantine) = &fixture.quarantine
        && quarantine.exists()
    {
        std::fs::remove_dir_all(quarantine).expect("remove interrupted quarantine directory");
    }
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
            .expect("valid journal JSON");
    assert!(journal["snapshot"].is_array(), "snapshot population");
    assert!(journal["backup"].is_object(), "backup population");
    journal["quarantine"] = serde_json::Value::Null;
    std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("journal JSON"))
        .expect("clear quarantine record");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 1);
    fixture
        .repo
        .find_worktree("feature")
        .expect("registration")
        .prune(None)
        .expect("prune registration");
    fixture
        .repo
        .find_branch("feature", git2::BranchType::Local)
        .expect("branch")
        .delete()
        .expect("delete branch");
    assert!(!fixture.checkout.exists());

    let result = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("path"),
    )
    .expect("recovery completes");
    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!fixture.checkout.exists());
    assert!(!fixture.backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_recovery_resolves_observed_stale_states_without_losing_copies() {
    use std::os::unix::fs::MetadataExt;

    let mut cases = 0;
    for state in ["missing-registration", "gitlink-less-backup", "replaced-recovery"] {
        let fixture = linked_replay_fixture_with_interruption(state == "replaced-recovery");
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        assert_eq!(fixture.repo.worktrees().expect("registrations").len(), 1);
        fixture
            .repo
            .find_worktree("feature")
            .expect("registration")
            .prune(None)
            .expect("prune missing checkout registration");
        let backup = fixture.backup_staging.join("recovery");
        if state != "missing-registration" {
            fixture
                .repo
                .find_branch("feature", git2::BranchType::Local)
                .expect("branch")
                .delete()
                .expect("delete landed branch");
        }
        if state == "gitlink-less-backup" {
            std::fs::remove_file(backup.join(".git")).expect("gitlink already removed");
        }
        if state == "replaced-recovery" {
            let displaced = fixture.staging.join("displaced");
            std::fs::rename(&fixture.recovery, &displaced).expect("retain original inode");
            std::fs::create_dir(&fixture.recovery).expect("replacement recovery");
            std::fs::write(fixture.recovery.join("keep"), b"replacement data").expect("user data");
            assert_ne!(
                std::fs::metadata(&displaced).expect("original").ino(),
                std::fs::metadata(&fixture.recovery).expect("replacement").ino()
            );
            std::fs::remove_dir(fixture.quarantine.as_ref().expect("quarantine"))
                .expect("quarantine already gone");
        }
        let tip = fixture.repo.head().expect("HEAD").peel_to_commit().expect("commit");
        fixture.repo.branch("unrelated", &tip, false).expect("unrelated branch");
        let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
        assert_eq!(
            preflight.check("unrelated", false).expect("unrelated branch is unblocked"),
            None
        );
        let result = git_engine::prune_worktrees(repo_path).expect("independent recovery outcome");
        assert_eq!(result.cleanup_recovery.len(), 1, "{state}: {result:?}");
        if state == "gitlink-less-backup" {
            assert_eq!(
                result.cleanup_recovery[0].status,
                shared_types::StagedPathStatus::Completed
            );
            assert!(!fixture.record.exists());
            assert!(!backup.exists());
        } else {
            let outcome = &result.cleanup_recovery[0];
            assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
            assert!(
                !outcome.detail.as_ref().expect("typed cause").contains("operation in progress")
            );
            assert_eq!(
                &outcome.recovery_command[5..],
                &["--abandon-cleanup", fixture.pointer.to_str().expect("pointer")]
            );
            let retained = std::fs::read(backup.join("tracked")).expect("backup before abandon");
            let abandoned = if state == "missing-registration" {
                std::fs::hard_link(&fixture.record, fixture.record.with_extension("abandoned"))
                    .expect("interrupted abandonment after archive publication");
                let mut resumed =
                    git_engine::prune_worktrees(repo_path).expect("resume abandonment");
                assert_eq!(resumed.cleanup_recovery.len(), 1);
                resumed.cleanup_recovery.remove(0)
            } else {
                git_engine::abandon_merge_cleanup(repo_path, &fixture.pointer)
                    .expect("explicit abandonment")
            };
            assert_eq!(abandoned.status, shared_types::StagedPathStatus::Completed);
            assert!(
                abandoned
                    .detail
                    .expect("retained paths")
                    .contains(backup.to_str().expect("backup"))
            );
            assert_eq!(std::fs::read(backup.join("tracked")).expect("retained backup"), retained);
            assert!(!fixture.record.exists());
            assert!(!fixture.pointer.exists());
            assert!(fixture.record.with_extension("abandoned").exists());
            let retry = git_engine::prune_worktrees(repo_path).expect("journal no longer replayed");
            assert_eq!(retry.cleanup_recovery.len(), 0);
            if state == "replaced-recovery" {
                assert_eq!(
                    std::fs::read(fixture.recovery.join("keep")).expect("retained copy"),
                    b"replacement data"
                );
            }
        }
        cases += 1;
    }
    assert_eq!(cases, 3);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_abandonment_refuses_symlinked_staging_root() {
    let fixture = detached_replay_fixture();
    let root = fixture.staging.parent().expect("staging root");
    let relocated = root.with_extension("relocated");
    let pointer = std::fs::read(&fixture.pointer).expect("pointer bytes");
    let journal = std::fs::read(&fixture.record).expect("journal bytes");
    std::fs::rename(root, &relocated).expect("relocate staging root");
    std::os::unix::fs::symlink(&relocated, root).expect("replace staging root with symlink");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let error = git_engine::abandon_merge_cleanup(repo_path, &fixture.pointer)
        .expect_err("abandonment must not traverse symlinked root");
    assert!(matches!(error, shared_errors::Error::MergeCleanupRecovery { .. }));
    assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), pointer);
    assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), journal);
    assert!(!fixture.record.with_extension("abandoned").exists());
    assert_eq!(std::fs::read(fixture.staged.join("tracked")).expect("retained data"), b"tracked");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_abandons_reused_checkout_and_replaced_staging_without_deleting_directories() {
    use std::os::unix::fs::MetadataExt;

    let mut cases = 0;
    for replace_staging in [false, true] {
        let fixture = detached_replay_fixture();
        let displaced = fixture.staging.with_extension("displaced");
        let replacement = if replace_staging {
            std::fs::rename(&fixture.staging, &displaced).expect("retain old staging inode");
            std::fs::create_dir(&fixture.staging).expect("replace staging directory");
            assert_ne!(
                std::fs::metadata(&displaced).expect("old").ino(),
                std::fs::metadata(&fixture.staging).expect("new").ino()
            );
            &fixture.staging
        } else {
            std::fs::create_dir(&fixture.checkout).expect("reuse original checkout path");
            assert_ne!(
                std::fs::metadata(&fixture.staged).expect("old").ino(),
                std::fs::metadata(&fixture.checkout).expect("new").ino()
            );
            &fixture.checkout
        };
        std::fs::write(replacement.join("keep"), b"replacement data").expect("replacement data");
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let tip = fixture.repo.head().expect("HEAD").peel_to_commit().expect("tip");
        fixture.repo.branch("unrelated", &tip, false).expect("unrelated branch");
        let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
        assert_eq!(preflight.check("unrelated", false).expect("unrelated branch unblocked"), None);
        let result = git_engine::prune_worktrees(repo_path).expect("replay failure");
        assert_eq!(result.cleanup_recovery.len(), 1);
        assert_eq!(
            &result.cleanup_recovery[0].recovery_command[5..],
            &["--abandon-cleanup", fixture.pointer.to_str().expect("pointer")]
        );
        let intent = fixture.pointer.with_file_name(
            fixture
                .pointer
                .file_name()
                .expect("name")
                .to_str()
                .expect("UTF8")
                .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
        );
        assert!(intent.is_file());
        git_engine::abandon_merge_cleanup(repo_path, &fixture.pointer)
            .expect("explicit abandonment");
        assert!(!fixture.record.exists());
        assert!(!fixture.pointer.exists());
        assert!(!intent.exists());
        assert_eq!(
            std::fs::read(replacement.join("keep")).expect("replacement retained"),
            b"replacement data"
        );
        let original =
            if replace_staging { displaced.join("checkout") } else { fixture.staged.clone() };
        assert_eq!(std::fs::read(original.join("tracked")).expect("original retained"), b"tracked");
        assert!(
            git_engine::prune_worktrees(repo_path)
                .expect("no further replay")
                .cleanup_recovery
                .is_empty()
        );
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_refuses_parent_traversal_in_journal_without_removing_paths() {
    let fixture = linked_replay_fixture();
    let backup = fixture.backup_staging.join("recovery");
    let original = std::fs::read(&fixture.record).expect("journal");
    let pointer = std::fs::read(&fixture.pointer).expect("pointer");
    let mut journal: serde_json::Value = serde_json::from_slice(&original).expect("JSON");
    let checkout = std::path::PathBuf::from(journal["checkout"].as_str().expect("checkout"));
    journal["checkout"] = serde_json::json!(
        checkout
            .parent()
            .expect("parent")
            .join("..")
            .join(checkout.parent().expect("parent").file_name().expect("parent name"))
            .join(checkout.file_name().expect("name"))
    );
    let tampered = serde_json::to_vec(&journal).expect("tampered JSON");
    std::fs::write(&fixture.record, &tampered).expect("tampered journal");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    let error = preflight.check("feature", false).expect_err("tampered journal refusal");
    assert!(matches!(error, shared_errors::Error::MergeCleanupRecovery { .. }), "{error}");
    let result = git_engine::prune_worktrees(repo_path).expect("recovery outcomes");
    assert_recovery_requires_attention(&result);
    assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), tampered);
    assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), pointer);
    assert_eq!(std::fs::read(backup.join("tracked")).expect("retained backup"), b"tracked");
    assert!(fixture.staging.is_dir());
    assert!(!fixture.checkout.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_staging_metadata_with_user_data_is_named_and_retained() {
    let fixture = detached_replay_fixture();
    let metadata = fixture.staging.join(APPLEDOUBLE_METADATA);
    std::fs::write(&metadata, b"user data disguised as metadata").expect("metadata-named file");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repo_path).expect("report metadata");
    assert_eq!(result.cleanup_recovery.len(), 1);
    let outcome = &result.cleanup_recovery[0];
    assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
    let detail = outcome.detail.as_deref().expect("metadata advice");
    assert!(detail.contains(metadata.to_str().expect("metadata path")), "{detail}");
    assert!(detail.contains("remove it manually"), "{detail}");
    assert_eq!(
        std::fs::read(&metadata).expect("retained metadata"),
        b"user data disguised as metadata"
    );
    assert!(fixture.record.is_file());
    std::fs::remove_file(&metadata).expect("follow advice");
    let retry = git_engine::prune_worktrees(repo_path).expect("retry");
    assert_eq!(retry.cleanup_recovery.len(), 1);
    assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_snapshot_removal_refuses_unrecorded_appledouble_before_deleting_entries() {
    let fixture = detached_replay_fixture();
    let recovery = fixture.staging.join("recovery");
    std::fs::rename(&fixture.staged, &recovery).expect("recovery copy");
    let metadata = recovery.join(APPLEDOUBLE_METADATA);
    std::fs::write(&metadata, b"user data").expect("metadata-named file");
    let mut entries = [
        SnapshotEntry::new(".git".into(), SnapshotKind::File),
        SnapshotEntry::new("tracked".into(), SnapshotKind::File),
    ];
    record_entries(&recovery, &mut entries);
    let mut phases = 0;
    let error =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |_, _| {
            phases += 1;
            Ok(())
        })
        .expect_err("metadata requires manual disposition");
    assert_eq!(phases, 1);
    assert!(error.to_string().contains(metadata.to_str().expect("metadata path")), "{error}");
    assert!(error.to_string().contains("remove it manually"), "{error}");
    assert!(fixture.record.is_file());
    assert_eq!(std::fs::read(&metadata).expect("metadata retained"), b"user data");
    assert_eq!(std::fs::read(recovery.join("tracked")).expect("checkout retained"), b"tracked");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_tolerates_replaced_nested_recorded_ds_store() {
    let mut cases = 0;
    for quarantined in [false, true] {
        let fixture = recorded_quarantine_fixture_over(
            &["vendor", "vendor/gpui-kit-assets", "vendor/gpui-kit-assets/assets"],
            &[
                (TRACKED_FILE, TRACKED_BYTES),
                ("vendor/gpui-kit-assets/assets/.DS_Store", FINDER_RECORDED_BYTES),
            ],
        );
        let finder = fixture.recovery.join("vendor/gpui-kit-assets/assets/.DS_Store");
        let retained = fixture._root.path().join("old-finder-inode");
        if quarantined {
            let record: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                    .expect("JSON");
            let entries = record["snapshot"].as_array().expect("snapshot");
            assert!(!entries.is_empty());
            let index = entries
                .iter()
                .position(|entry| entry["relative"] == "vendor/gpui-kit-assets/assets/.DS_Store")
                .expect("recorded Finder index");
            std::fs::rename(&finder, fixture.quarantine.join(index.to_string()))
                .expect("crash after quarantining Finder file");
        } else {
            std::fs::remove_dir(&fixture.quarantine).expect("vanished quarantine");
            std::fs::rename(&finder, &retained).expect("keep recorded inode alive");
        }
        std::fs::write(&finder, FINDER_REWRITTEN_BYTES).expect("Finder replacement");
        let result =
            git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
                .expect("replay completes");
        assert_eq!(result.cleanup_recovery.len(), 1);
        assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert!(!fixture.record.exists());
        assert!(!fixture.staging.exists());
        if !quarantined {
            assert_eq!(
                std::fs::read(retained).expect("original retained outside staging"),
                FINDER_RECORDED_BYTES
            );
        }
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[cfg(unix)]
#[test]
fn branch_delete_preserves_branch_claimed_by_pending_detached_cleanup() {
    let fixture = detached_replay_fixture();
    let path = fixture.repo.workdir().unwrap().to_str().unwrap();
    let tip = fixture.repo.refname_to_id("refs/heads/feature").unwrap();
    let error = git_engine::delete_branch(
        path,
        &shared_types::BranchDeleteRequest {
            branch_name: "feature".to_owned(),
            force: true,
            expected_tip_oid: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::Git { operation: "delete_branch", .. }));
    assert_eq!(fixture.repo.refname_to_id("refs/heads/feature").unwrap(), tip);
    assert!(fixture.staged.join("tracked").is_file());
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_keeps_copies_when_registration_reaches_the_checkout_through_a_symlink() {
    let fixture = linked_replay_fixture();
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), 1);
    let parent = fixture.checkout.parent().expect("checkout parent");
    let links = tempfile::tempdir().expect("link root");
    let alias = links.path().join("alias");
    std::os::unix::fs::symlink(parent, &alias).expect("parent alias");
    let aliased = alias.join(fixture.checkout.file_name().expect("checkout name"));
    let gitdir = fixture.repo.path().join("worktrees/feature/gitdir");
    std::fs::write(&gitdir, format!("{}\n", aliased.join(".git").display())).expect("alias gitdir");
    assert_ne!(
        fixture.repo.find_worktree("feature").expect("registration").path(),
        fixture.checkout.as_path()
    );
    assert_eq!(
        aliased.parent().expect("alias parent").canonicalize().expect("resolved alias"),
        parent.canonicalize().expect("checkout parent")
    );
    std::fs::remove_dir_all(fixture.backup_staging.join("recovery")).expect("lost backup");
    fixture
        .repo
        .find_reference("refs/heads/feature")
        .expect("branch")
        .delete()
        .expect("delete branch");

    let result = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("path"),
    )
    .expect("independent recovery outcomes");

    assert!(
        result
            .cleanup_recovery
            .iter()
            .any(|outcome| outcome.status == shared_types::StagedPathStatus::RequiresAttention),
        "{result:?}"
    );
    assert_recovery_requires_attention(&result);
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
    assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), 1);
}
