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

#[cfg(unix)]
const APPLEDOUBLE_METADATA: &str = "._notes";
const CHANGED_MTIME_OFFSET: std::time::Duration = std::time::Duration::from_secs(60);
#[cfg(unix)]
const TEST_QUARANTINE_RECORD: &str = "snapshot-quarantine-record";
#[cfg(unix)]
const UNVERIFIED_INVALID_REPOSITORY: &str =
    "worktree reservation state could not be verified: the worktree is not a valid repository";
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
fn assert_atomic_initial_record_publish(function_name: &str) {
    use syn::visit::Visit;

    struct PublisherFound {
        found: bool,
        expected: &'static str,
    }

    impl<'ast> Visit<'ast> for PublisherFound {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let syn::Expr::Path(function) = call.func.as_ref() {
                let atomic_publish = function
                    .path
                    .segments
                    .iter()
                    .map(|segment| segment.ident.to_string())
                    .eq(["crate", "atomic_write", self.expected].into_iter().map(str::to_owned));
                if atomic_publish
                    && matches!(
                        call.args.iter().nth(2),
                        Some(syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Bool(value),
                            ..
                        })) if value.value
                    )
                {
                    self.found = true;
                }
            }
            syn::visit::visit_expr_call(self, call);
        }
    }

    let source = include_str!("../../src/merge_cleanup.rs");
    let parsed = syn::parse_file(source).expect("parse merge cleanup module");
    let function = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Fn(function) if function.sig.ident == function_name => Some(function),
            _ => None,
        })
        .expect("record writer");
    let mut found = PublisherFound {
        found: false,
        expected: if function_name == "write_merge_cleanup_journal" {
            "publish_prefixed"
        } else {
            "publish"
        },
    };
    found.visit_block(&function.block);
    assert!(found.found, "{function_name} must atomically publish a new record");
}

#[cfg(unix)]
fn replay_with_truncated_temporary_record(writer: &str, pointer_temporary: bool) {
    use git_engine::MergeCleanupMovePhase;

    assert_atomic_initial_record_publish(writer);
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
    let journal = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let pointer = repo.commondir().join(format!(
        "{TEST_JOURNAL_POINTER_PREFIX}{}.json",
        staging.file_name().expect("staging name").to_string_lossy()
    ));
    let temporary_parent =
        if pointer_temporary { repo.commondir() } else { staging.parent().expect("staging root") };
    let temporary = if pointer_temporary {
        temporary_parent.join(".tmp-truncated-merge-cleanup-record")
    } else {
        temporary_parent.join(format!(
            ".{}.tmp-crash",
            staging.file_name().expect("staging name").to_string_lossy()
        ))
    };
    std::fs::write(&temporary, b"{").expect("truncated temporary record");
    std::fs::File::open(&temporary).expect("temporary file").sync_all().expect("sync temporary");
    std::fs::File::open(temporary_parent)
        .expect("temporary parent")
        .sync_all()
        .expect("sync parent");
    if !pointer_temporary {
        std::fs::remove_file(&journal).expect("unpublished initial journal");
        std::fs::write(staging.join(".DS_Store"), b"finder").expect("Finder metadata");
        std::fs::write(staging_root.join(".DS_Store"), b"finder").expect("root Finder metadata");
    }
    assert!(temporary.is_file());
    assert_eq!(journal.is_file(), pointer_temporary);
    assert!(pointer.is_file());

    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay ignores truncated temporary record");

    assert!(checkout.join("tracked").is_file());
    assert!(!staging.exists());
    assert!(!journal.exists());
    assert!(!pointer.exists());
    if !pointer_temporary {
        assert!(!temporary.exists());
        assert!(!staging_root.exists());
    }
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
fn merge_cleanup_pointer_publish_ignores_truncated_temporary_record() {
    replay_with_truncated_temporary_record("write_merge_cleanup_pointer", true);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_initial_journal_publish_ignores_truncated_temporary_record() {
    replay_with_truncated_temporary_record("write_merge_cleanup_journal", false);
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
#[test]
fn snapshot_removal_has_no_redundant_bound_all_entry_point() {
    let source = include_str!("../../src/staged_directory_removal.rs");
    let parsed = syn::parse_file(source).expect("parse snapshot removal module");
    let public_removers = parsed
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function)
                if matches!(function.vis, syn::Visibility::Public(_))
                    && function.sig.ident.to_string().starts_with("remove_snapshot_directory") =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(public_removers.len() >= 5);
    assert!(
        public_removers
            .iter()
            .all(|function| function.sig.ident != "remove_snapshot_directory_bound_all")
    );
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
fn merge_cleanup_replay_refuses_forged_detached_branch_then_restores_original() {
    let fixture = detached_replay_fixture();
    let original = std::fs::read(&fixture.record).expect("journal");
    let pointer = std::fs::read(&fixture.pointer).expect("pointer");
    let linked = git2::Repository::open(&fixture.staged).expect("staged repository");
    let head_path = linked.path().join("HEAD");
    let head = std::fs::read(&head_path).expect("detached HEAD");
    let commit = linked.head().expect("HEAD").peel_to_commit().expect("commit");
    let parent = fixture.repo.find_commit(commit.id()).expect("repository-owned commit");
    fixture.repo.branch("same-tip", &parent, false).expect("same-tip branch");
    let tree = parent.tree().expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    let divergent = fixture
        .repo
        .commit(None, &signature, &signature, "divergent", &tree, &[&parent])
        .expect("divergent commit");
    let divergent = fixture.repo.find_commit(divergent).expect("divergent commit");
    fixture.repo.branch("different-tip", &divergent, false).expect("different-tip branch");
    let population = fixture.repo.worktrees().expect("registered worktrees").len();
    assert_eq!(population, 1);
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let forged_branches = [
        ("refs/heads/same-tip", "detached HEAD transition names the recorded branch"),
        ("refs/heads/different-tip", "cleanup branch matches its registered checkout HEAD"),
    ];
    let mut refused = 0;
    for (branch_ref, failed_check) in forged_branches {
        let mut journal: serde_json::Value =
            serde_json::from_slice(&original).expect("journal JSON");
        journal["branch_ref"] = serde_json::json!(branch_ref);
        let bytes = serde_json::to_vec(&journal).expect("journal bytes");
        std::fs::write(&fixture.record, &bytes).expect("journal branch");
        let result = git_engine::prune_worktrees(repo_path).expect("detached recovery outcome");
        assert_recovery_requires_attention(&result);
        assert_eq!(result.cleanup_recovery.len(), 1);
        let detail = result.cleanup_recovery[0].detail.as_ref().expect("replay and discovery");
        assert!(detail.contains(failed_check));
        assert!(detail.contains("pending cleanup ownership discovery"));
        assert!(result.pruned_registrations.is_empty());
        assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), population);
        assert!(!fixture.checkout.exists());
        assert_eq!(std::fs::read(&head_path).expect("retained HEAD"), head);
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("retained checkout"),
            b"tracked"
        );
        assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), bytes);
        assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), pointer);
        refused += 1;
    }
    assert_eq!(refused, 2);
    std::fs::write(&fixture.record, original).expect("restore journal");
    assert!(!linked.head().expect("detached before replay").is_branch());
    let result = git_engine::prune_worktrees(repo_path).expect("retry detached checkout");
    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    let linked = git2::Repository::open(&fixture.checkout).expect("restored linked repository");
    assert_eq!(linked.head().expect("branch HEAD").name(), Ok("refs/heads/feature"));
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_quarantine_creation_before_identity_publication() {
    use std::os::unix::fs::MetadataExt;

    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged)
        .expect("staged repository")
        .set_head("refs/heads/feature")
        .expect("registered branch");
    let recovery = fixture.staging.join("recovery");
    std::fs::rename(&fixture.staged, &recovery).expect("move checkout to recovery");
    let metadata = std::fs::metadata(&recovery).expect("recovery identity");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let quarantine = fixture.staging.join(TEST_PENDING_QUARANTINE_NAME);
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
            .expect("parse journal");
    record["snapshot"] = serde_json::to_value(&entries).expect("snapshot value");
    record["quarantine"] = serde_json::json!({
        "path": quarantine,
        "staged": [metadata.dev(), metadata.ino()],
        "quarantine": [0, 0],
    });
    std::fs::write(&fixture.record, serde_json::to_vec(&record).expect("journal bytes"))
        .expect("publish pending record");
    std::fs::File::open(&fixture.record).expect("journal file").sync_all().expect("sync journal");
    std::fs::File::open(fixture.staging.parent().expect("staging root"))
        .expect("staging root")
        .sync_all()
        .expect("sync staging root");
    std::fs::create_dir(&quarantine).expect("quarantine created before crash");
    std::fs::write(quarantine.join(".DS_Store"), b"finder").expect("Finder metadata");
    std::fs::File::open(&quarantine)
        .expect("quarantine directory")
        .sync_all()
        .expect("sync quarantine");

    git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("repository path"),
    )
    .expect("replay pending quarantine");

    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!quarantine.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_backup_created_before_identity_publication() {
    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged)
        .expect("staged repository")
        .set_head("refs/heads/feature")
        .expect("registered branch");
    let mut backup_staging = None;
    let result = git_engine::recovery_checkout_with(&fixture.staged, |directory| {
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&fixture.record)?)
            .map_err(std::io::Error::other)?;
        assert_eq!(record["backup"]["path"], serde_json::json!(directory.join("recovery")));
        assert!(record["backup"]["directory_identity"].is_null());
        assert!(record["backup"]["identity"].is_null());
        assert!(directory.is_dir());
        std::fs::write(directory.join(".DS_Store"), b"finder")?;
        backup_staging = Some(directory.to_path_buf());
        Err(std::io::ErrorKind::Interrupted.into())
    });
    assert!(matches!(result, Err(shared_errors::Error::Git { .. })));
    let backup_staging = backup_staging.expect("recorded backup staging");
    let staging_root = fixture.staging.parent().expect("staging root");
    assert!(backup_staging.is_dir());
    assert!(fixture.record.is_file());

    git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("repository path"),
    )
    .expect("replay pending backup directory");

    let linked = git2::Repository::open(&fixture.checkout).expect("restored linked repository");
    assert_eq!(linked.head().expect("branch HEAD").name(), Ok("refs/heads/feature"));
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!staging_root.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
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
fn merge_cleanup_replay_finds_external_checkout_after_registration_prune() {
    let fixture = linked_replay_fixture();
    let registration = fixture.repo.find_worktree("feature").expect("registration");
    assert!(registration.is_prunable(None).expect("prunable registration"));
    registration.prune(None).expect("prune registration");
    fixture
        .repo
        .find_branch("feature", git2::BranchType::Local)
        .expect("feature branch")
        .delete()
        .expect("delete feature branch");
    let registered = fixture.repo.worktrees().expect("worktrees");
    assert_eq!(registered.len(), 0);
    git_engine::prune_worktrees(fixture.repo.workdir().expect("workdir").to_str().expect("path"))
        .expect("replay after registration prune");
    assert!(!fixture.checkout.exists());
    assert!(!fixture.backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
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
#[test]
fn snapshot_quarantine_intent_is_durable_before_directory_creation() {
    let root = tempfile::tempdir().expect("fixture root");
    let recovery = root.path().join("recovery");
    std::fs::create_dir(&recovery).expect("recovery directory");
    std::fs::write(recovery.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let mut publications = Vec::new();

    remove_snapshot_directory(&recovery, &entries, |path, identity| {
        if identity.quarantine == git_engine::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
        {
            assert!(!path.exists());
        } else {
            assert!(path.is_dir());
        }
        record_test_quarantine(path, identity)?;
        publications.push(path.to_path_buf());
        Ok(())
    })
    .expect("snapshot removal");

    assert_eq!(publications.len(), 2);
    assert_eq!(publications[0], publications[1]);
    assert!(!recovery.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_records_quarantine_before_snapshot_renames() {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;
    use std::os::unix::fs::MetadataExt;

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
    let recovery_metadata = std::fs::metadata(&recovery).expect("recovery metadata");
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let mut phases = Vec::new();

    git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, path| {
        let bytes = std::fs::read(&record)?;
        let saved: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        let quarantine = match phase {
            SnapshotRemovalPhase::Recorded => path,
            SnapshotRemovalPhase::RootMoved => {
                path.parent().ok_or(std::io::ErrorKind::InvalidData)?
            }
        };
        assert_eq!(saved["quarantine"]["path"].as_str(), quarantine.to_str());
        assert_eq!(
            saved["quarantine"]["staged"],
            serde_json::json!([recovery_metadata.dev(), recovery_metadata.ino()])
        );
        let quarantine_metadata = std::fs::metadata(quarantine)?;
        assert_eq!(
            saved["quarantine"]["quarantine"],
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
    assert!(record.exists());
    assert!(!recovery.exists());
    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay completed snapshot");
    assert!(!record.exists());
    assert!(!staging.exists());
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
const NESTED_RECORDED_DIRECTORIES: &[&str] = &["crates", "crates/inner"];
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
fn merge_cleanup_replay_retires_journal_whose_quarantine_already_vanished() {
    let fixture = vanished_quarantine_fixture();
    assert!(fixture.record.is_file());

    git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("replay retires the stale journal");

    assert!(!fixture.checkout.exists());
    assert!(!fixture.recovery.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.staging.exists());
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
fn merge_cleanup_replay_names_the_foreign_entry_that_blocks_recovery() {
    let fixture = vanished_quarantine_fixture();
    let late = fixture.recovery.join("late-file");
    std::fs::write(&late, b"keep").expect("unrecorded child");

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    let detail = result
        .cleanup_recovery
        .iter()
        .find_map(|outcome| outcome.detail.as_deref())
        .expect("blocked detail");
    assert!(detail.contains(late.to_str().expect("late path")), "{detail}");
    assert!(detail.contains("remove it manually"), "{detail}");
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
const UNSEARCHABLE_DIRECTORY_MODE: u32 = 0o600;

#[cfg(unix)]
const SEARCHABLE_DIRECTORY_MODE: u32 = 0o700;

#[cfg(unix)]
const CLEANUP_METADATA_CHECK_TEXT: &str = "cleanup path metadata read";

#[cfg(unix)]
struct DirectoryModeRestore(std::path::PathBuf);

#[cfg(unix)]
impl Drop for DirectoryModeRestore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        let restored = std::fs::set_permissions(
            &self.0,
            std::fs::Permissions::from_mode(SEARCHABLE_DIRECTORY_MODE),
        );
        assert!(restored.is_ok() || std::thread::panicking(), "restore directory permissions");
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_reports_a_metadata_read_failure_instead_of_naming_finder_metadata() {
    use std::os::unix::fs::PermissionsExt;

    assert_ne!(unsafe { libc::geteuid() }, 0, "requires a non-root test runner");
    let fixture = vanished_quarantine_fixture_over(&["crates"], &[(TRACKED_FILE, TRACKED_BYTES)]);
    let recorded = fixture.recovery.join("crates");
    let finder = recorded.join(FINDER_METADATA);
    let late = recorded.join("late-file");
    std::fs::write(&finder, b"finder").expect("Finder metadata");
    std::fs::write(&late, b"keep").expect("unrecorded child");
    let restore = DirectoryModeRestore(recorded.clone());
    std::fs::set_permissions(
        &recorded,
        std::fs::Permissions::from_mode(UNSEARCHABLE_DIRECTORY_MODE),
    )
    .expect("drop search permission");
    assert_eq!(
        std::fs::metadata(&recorded).expect("recorded directory").permissions().mode() & 0o777,
        UNSEARCHABLE_DIRECTORY_MODE
    );
    assert_eq!(std::fs::read_dir(&recorded).expect("readable directory").count(), 2);
    assert!(std::fs::symlink_metadata(&finder).is_err(), "lstat must fail without search");

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    let detail = result
        .cleanup_recovery
        .iter()
        .find_map(|outcome| outcome.detail.as_deref())
        .expect("blocked detail");
    assert!(detail.contains(CLEANUP_METADATA_CHECK_TEXT), "{detail}");
    assert!(detail.contains(finder.to_str().expect("finder path")), "{detail}");
    assert!(!detail.contains("remove it manually"), "{detail}");
    drop(restore);
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    assert!(finder.is_file());
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_names_a_foreign_file_nested_under_a_recorded_directory() {
    let fixture = vanished_quarantine_fixture_over(
        NESTED_RECORDED_DIRECTORIES,
        &[(TRACKED_FILE, TRACKED_BYTES)],
    );
    let recorded_parent = fixture.recovery.join("crates");
    let recorded_leaf = recorded_parent.join("inner");
    let late = recorded_leaf.join("late-file");
    std::fs::write(&late, b"keep").expect("unrecorded nested child");

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    let detail = result
        .cleanup_recovery
        .iter()
        .find_map(|outcome| outcome.detail.as_deref())
        .expect("blocked detail");
    let late_path = late.to_str().expect("late path");
    assert!(detail.contains(late_path), "{detail}");
    assert!(detail.contains("remove it manually"), "{detail}");
    let without_named_entry = detail.replace(late_path, "");
    assert!(
        !without_named_entry.contains(recorded_parent.to_str().expect("parent path")),
        "{detail}"
    );
    assert!(recorded_leaf.is_dir());
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_removes_unrecorded_finder_metadata_nested_in_recovery() {
    let fixture = vanished_quarantine_fixture_over(
        NESTED_RECORDED_DIRECTORIES,
        &[(TRACKED_FILE, TRACKED_BYTES)],
    );
    let finder_files = [
        fixture.recovery.join(FINDER_METADATA),
        fixture.recovery.join("crates").join(FINDER_METADATA),
        fixture.recovery.join("crates").join("inner").join(FINDER_METADATA),
    ];
    for finder in &finder_files {
        std::fs::write(finder, FINDER_REWRITTEN_BYTES).expect("unrecorded finder metadata");
    }
    assert_eq!(finder_files.iter().filter(|finder| finder.is_file()).count(), 3);
    assert!(fixture.record.is_file());

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("replay completes");

    assert!(!result.cleanup_recovery.is_empty(), "runtime recovery population");
    assert!(
        result
            .cleanup_recovery
            .iter()
            .all(|outcome| outcome.status == shared_types::StagedPathStatus::Completed),
        "{:?}",
        result.cleanup_recovery
    );
    assert!(!fixture.recovery.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.staging.exists());
}

#[cfg(unix)]
const QUARANTINED_DIRECTORY: &str = "crates";
#[cfg(unix)]
const QUARANTINED_INDEX: &str = "0";
#[cfg(unix)]
const OVER_DEPTH_COMPONENT: &str = "d";
#[cfg(unix)]
const RECOVERY_DEPTH_CAP: usize = 128;
#[cfg(unix)]
const OVER_CAP_JOURNAL_DEPTH: usize = RECOVERY_DEPTH_CAP + 2;

#[cfg(unix)]
fn fixture_with_directory_in_numbered_quarantine() -> (VanishedQuarantineFixture, std::path::PathBuf)
{
    let fixture = recorded_quarantine_fixture_over(
        &[QUARANTINED_DIRECTORY],
        &[(TRACKED_FILE, TRACKED_BYTES)],
    );
    let numbered = fixture.quarantine.join(QUARANTINED_INDEX);
    std::fs::rename(fixture.recovery.join(QUARANTINED_DIRECTORY), &numbered)
        .expect("crash window: recorded directory renamed into numbered quarantine");
    assert!(numbered.is_dir());
    assert!(!fixture.recovery.join(QUARANTINED_DIRECTORY).exists());
    assert!(fixture.record.is_file());
    (fixture, numbered)
}

#[cfg(unix)]
fn nested_directory_names(depth: usize) -> Vec<String> {
    (1..=depth).map(|level| vec![OVER_DEPTH_COMPONENT; level].join("/")).collect()
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_removes_lone_unrecorded_finder_metadata_in_numbered_quarantine_entry() {
    let (fixture, numbered) = fixture_with_directory_in_numbered_quarantine();
    let finder = numbered.join(FINDER_METADATA);
    std::fs::write(&finder, FINDER_REWRITTEN_BYTES).expect("unrecorded finder metadata");
    assert!(finder.is_file());

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("replay completes");

    assert!(!result.cleanup_recovery.is_empty(), "runtime recovery population");
    assert!(
        result
            .cleanup_recovery
            .iter()
            .all(|outcome| outcome.status == shared_types::StagedPathStatus::Completed),
        "{:?}",
        result.cleanup_recovery
    );
    assert!(!fixture.quarantine.exists());
    assert!(!fixture.recovery.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.staging.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_names_a_foreign_entry_inside_a_numbered_quarantine_entry() {
    let (fixture, numbered) = fixture_with_directory_in_numbered_quarantine();
    let late = numbered.join("late-file");
    std::fs::write(&late, b"keep").expect("unrecorded child");

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    let detail = result
        .cleanup_recovery
        .iter()
        .find_map(|outcome| outcome.detail.as_deref())
        .expect("blocked detail");
    assert!(detail.contains(late.to_str().expect("late path")), "{detail}");
    assert!(detail.contains("remove it manually"), "{detail}");
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    assert!(numbered.is_dir());
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_names_the_entry_where_the_depth_cap_was_hit() {
    let directories = nested_directory_names(OVER_CAP_JOURNAL_DEPTH);
    assert_eq!(directories.len(), OVER_CAP_JOURNAL_DEPTH);
    let directory_refs = directories.iter().map(String::as_str).collect::<Vec<_>>();
    let fixture = vanished_quarantine_fixture_over(&directory_refs, &[]);
    let deepest = fixture.recovery.join(&directories[OVER_CAP_JOURNAL_DEPTH - 1]);
    let late = deepest.join("late-file");
    std::fs::write(&late, b"keep").expect("unrecorded child below the cap");
    let capped = fixture.recovery.join(&directories[RECOVERY_DEPTH_CAP - 1]);
    assert_eq!(
        capped.strip_prefix(&fixture.recovery).expect("relative").components().count(),
        RECOVERY_DEPTH_CAP
    );

    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");

    assert_recovery_requires_attention(&result);
    let detail = result
        .cleanup_recovery
        .iter()
        .find_map(|outcome| outcome.detail.as_deref())
        .expect("blocked detail");
    let capped_path = capped.to_str().expect("capped path");
    assert!(detail.contains(capped_path), "{detail}");
    let capped_child = capped.join(OVER_DEPTH_COMPONENT);
    assert!(!detail.contains(capped_child.to_str().expect("child path")), "{detail}");
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
fn record_nested_checkout_snapshot(
    depth: usize,
) -> (std::io::Result<Vec<SnapshotEntry>>, std::path::PathBuf, tempfile::TempDir) {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("fixture root");
    let staging = root.path().join("staging");
    let checkout = staging.join("checkout");
    let deepest = (0..depth).fold(checkout.clone(), |path, _| path.join(OVER_DEPTH_COMPONENT));
    std::fs::create_dir_all(&deepest).expect("nested checkout");
    let staging_metadata = std::fs::symlink_metadata(&staging).expect("staging metadata");
    let checkout_metadata = std::fs::symlink_metadata(&checkout).expect("checkout metadata");
    let result = record_staged_checkout_snapshot(
        &staging,
        "checkout",
        (staging_metadata.dev(), staging_metadata.ino()),
        (checkout_metadata.dev(), checkout_metadata.ino()),
    );
    (result, deepest, root)
}

#[cfg(unix)]
#[test]
fn snapshot_capture_accepts_a_tree_one_level_below_the_depth_cap() {
    let (result, _, _root) = record_nested_checkout_snapshot(RECOVERY_DEPTH_CAP - 1);

    let entries = result.expect("tree below the cap records");

    assert_eq!(entries.len(), RECOVERY_DEPTH_CAP - 1);
    assert!(entries.iter().all(|entry| matches!(entry.kind, SnapshotKind::Directory)));
}

#[cfg(unix)]
#[test]
fn snapshot_capture_refuses_a_tree_at_the_depth_cap_and_names_the_entry() {
    let (result, deepest, _root) = record_nested_checkout_snapshot(RECOVERY_DEPTH_CAP);

    let Err(error) = result else {
        panic!("tree at the cap is refused");
    };

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    let detail = error.to_string();
    assert!(detail.contains(deepest.to_str().expect("deepest path")), "{detail}");
    assert!(deepest.is_dir());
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
fn merge_cleanup_replays_record_before_checkout_move() {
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
    assert!(result.is_err());
    let staging = staging.expect("recorded stage");
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    assert!(record.is_file());
    assert!(checkout.join("tracked").is_file());
    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay move record");
    assert!(checkout.join("tracked").is_file());
    assert!(!staging.exists());
    assert!(!record.exists());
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
fn replay_merge_cleanup_recovery_move_after_phase(
    interrupted_phase: git_engine::MergeCleanupMovePhase,
) {
    use git_engine::MergeCleanupMovePhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    let repo = git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    create_registered_cleanup_checkout(&repo, &checkout);
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage checkout");
    let staging = staged.parent().expect("staging").to_path_buf();
    let backup_staging = tempfile::Builder::new()
        .prefix("gitvane-merge-cleanup-")
        .tempdir_in(staging.parent().expect("staging root"))
        .expect("backup staging")
        .keep();
    let backup = backup_staging.join("recovery");
    std::fs::create_dir(&backup).expect("backup");
    std::fs::write(backup.join("tracked"), b"tracked").expect("backup file");
    std::fs::copy(staged.join(".git"), backup.join(".git")).expect("backup gitlink");
    let result = git_engine::move_merge_cleanup_recovery_with(&staged, &backup, |phase, _| {
        if phase == interrupted_phase {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        Ok(())
    });
    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::Interrupted));
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    assert!(record.is_file());
    match interrupted_phase {
        MergeCleanupMovePhase::RecoveryRecorded => assert!(staged.is_dir()),
        MergeCleanupMovePhase::RecoveryMoved => assert!(staging.join("recovery").is_dir()),
        _ => panic!("invalid recovery move phase"),
    }

    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("replay recovery move");
    assert!(checkout.join("tracked").is_file());
    assert!(!backup_staging.exists());
    assert!(!staging.exists());
    assert!(!record.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_recovery_record_before_move() {
    replay_merge_cleanup_recovery_move_after_phase(
        git_engine::MergeCleanupMovePhase::RecoveryRecorded,
    );
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_recovery_record_after_move() {
    replay_merge_cleanup_recovery_move_after_phase(
        git_engine::MergeCleanupMovePhase::RecoveryMoved,
    );
}

#[cfg(unix)]
fn replay_merge_cleanup_after_staging_removal_failure(
    interrupted_phase: git_engine::staged_directory_removal::SnapshotRemovalPhase,
) {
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
    let result =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, _| {
            if std::mem::discriminant(&phase) == std::mem::discriminant(&interrupted_phase) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    assert!(result.is_err());
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let late = staging.join("late-file");
    std::fs::write(&late, b"keep").expect("concurrent file");
    std::fs::write(staging.join(".DS_Store"), b"finder").expect("Finder metadata");

    let error = git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");
    assert_recovery_requires_attention(&error);
    assert!(record.is_file());
    assert_eq!(std::fs::read(&late).expect("late file"), b"keep");
    std::fs::remove_file(late).expect("remove late file");
    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("next replay completes");
    assert!(!staging.exists());
    assert!(!record.exists());
    assert!(!checkout.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_record_survives_staging_removal_failure_before_first_rename() {
    replay_merge_cleanup_after_staging_removal_failure(
        git_engine::staged_directory_removal::SnapshotRemovalPhase::Recorded,
    );
}

#[cfg(unix)]
#[test]
fn merge_cleanup_record_survives_staging_removal_failure_after_root_rename() {
    replay_merge_cleanup_after_staging_removal_failure(
        git_engine::staged_directory_removal::SnapshotRemovalPhase::RootMoved,
    );
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_is_scoped_to_repository_staging_root() {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_a_path = root.path().join("repo-a");
    let repo_b_path = root.path().join("repo-b");
    git2::Repository::init(&repo_a_path).expect("repository A");
    let repo_b = git2::Repository::init(&repo_b_path).expect("repository B");
    let checkout = root.path().join("checkout-b");
    std::fs::create_dir(&checkout).expect("checkout B");
    std::fs::write(checkout.join("tracked"), b"tracked").expect("tracked file");
    let staged = git_engine::stage_merge_cleanup_worktree_with(
        &repo_b,
        checkout.to_str().expect("checkout path"),
        "feature",
        "refs/heads/feature",
        |_, _| Ok(()),
    )
    .expect("stage B");
    let staging = staged.parent().expect("staging").to_path_buf();
    let recovery = staging.join("recovery");
    std::fs::rename(&staged, &recovery).expect("recovery B");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let result =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, None, &entries, |phase, _| {
            if matches!(phase, SnapshotRemovalPhase::Recorded) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    assert!(result.is_err());
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");

    git_engine::prune_worktrees(repo_a_path.to_str().expect("repository A path")).expect("prune A");
    assert!(record.is_file());
    assert!(staging.is_dir());
    git_engine::prune_worktrees(repo_b_path.to_str().expect("repository B path"))
        .expect("replay B");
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

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_refuses_foreign_staging_path_without_deletion() {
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
    let staging = staging.expect("recorded staging");
    let record = git_engine::merge_cleanup_journal_path(&staging).expect("journal path");
    let original = std::fs::read(&record).expect("journal");
    let mut forged: serde_json::Value = serde_json::from_slice(&original).expect("journal JSON");
    forged["staging"] = serde_json::json!(root.path().join("foreign-staging"));
    std::fs::write(&record, serde_json::to_vec(&forged).expect("forged journal"))
        .expect("replace journal");

    let error = git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("independent recovery outcomes");
    assert_recovery_requires_attention(&error);
    assert!(staging.join("checkout/tracked").is_file());
    assert!(record.is_file());
    assert!(!checkout.exists());
    std::fs::write(&record, original).expect("restore journal");
    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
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
fn interrupt_backup_before_identity(fixture: &DetachedReplayFixture) -> std::path::PathBuf {
    let mut backup_staging = None;
    let result = git_engine::recovery_checkout_with(&fixture.staged, |directory| {
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&fixture.record)?)
            .map_err(std::io::Error::other)?;
        assert_eq!(record["backup"]["path"], serde_json::json!(directory.join("recovery")));
        assert!(record["backup"]["directory_identity"].is_null());
        assert!(record["backup"]["identity"].is_null());
        assert!(record["backup"]["snapshot"].is_null());
        assert!(!record["snapshot"].as_array().expect("recorded checkout snapshot").is_empty());
        assert!(directory.is_dir());
        assert_eq!(std::fs::read_dir(directory)?.count(), 0);
        backup_staging = Some(directory.to_path_buf());
        Err(std::io::ErrorKind::Interrupted.into())
    });
    assert!(matches!(result, Err(shared_errors::Error::Git { .. })));
    backup_staging.expect("recorded empty backup sibling")
}

#[cfg(unix)]
#[test]
fn merge_cleanup_rolls_back_large_journal_with_recovery_orphan_and_finder_metadata() {
    const LARGE_JOURNAL_BYTES: usize = 5 * 1024 * 1024 / 2;
    const ORPHAN_NAME: &str = "gitvane-merge-cleanup-d5870c201be6207981ef1edc988a3789";
    let mut recovered = 0;
    for recorded_backup in [true, false] {
        let fixture = detached_replay_fixture();
        assert!(
            !git2::Repository::open(&fixture.staged)
                .expect("staged repository")
                .head()
                .expect("detached HEAD")
                .is_branch()
        );
        let root = fixture.staging.parent().expect("shared staging root");
        let orphan = if recorded_backup {
            interrupt_backup_before_identity(&fixture)
        } else {
            let orphan = root.join(ORPHAN_NAME);
            std::fs::create_dir(&orphan).expect("unrecorded orphan staging sibling");
            orphan
        };
        assert!(!git_engine::merge_cleanup_journal_path(&orphan).expect("orphan journal").exists());
        let recovery = fixture.staging.join("recovery");
        std::fs::rename(&fixture.staged, &recovery).expect("interrupted recovery move");
        assert!(
            !git2::Repository::open(&recovery)
                .expect("recovery repository")
                .head()
                .expect("detached recovery HEAD")
                .is_branch()
        );
        std::fs::write(root.join(".DS_Store"), b"Finder metadata").expect("Finder metadata");
        let mut journal = std::fs::read(&fixture.record).expect("valid journal");
        assert!(!journal.is_empty(), "runtime journal population");
        assert!(journal.len() < LARGE_JOURNAL_BYTES);
        journal.resize(LARGE_JOURNAL_BYTES, b' ');
        std::fs::write(&fixture.record, journal).expect("large valid journal");
        let before = std::fs::read_dir(root)
            .expect("fixture root inventory")
            .collect::<Result<Vec<_>, _>>()
            .expect("fixture entries");
        assert_eq!(before.len(), 4, "journal, staging/recovery, orphan, Finder file");
        let result = git_engine::prune_worktrees(
            fixture.repo.workdir().expect("workdir").to_str().expect("path"),
        )
        .expect("rollback exact interrupted state");
        assert_eq!(result.cleanup_recovery.len(), 1);
        assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert_eq!(
            std::fs::read(fixture.checkout.join("tracked")).expect("restored tracked file"),
            b"tracked"
        );
        let linked = git2::Repository::open(&fixture.checkout).expect("restored linked worktree");
        assert_eq!(linked.head().expect("restored branch HEAD").name(), Ok("refs/heads/feature"));
        assert!(!fixture.record.exists());
        assert!(!fixture.pointer.exists());
        assert!(!fixture.staging.exists());
        if recorded_backup {
            assert!(!orphan.exists());
            assert!(!root.exists());
        } else {
            let after = std::fs::read_dir(root)
                .expect("preserved root")
                .collect::<Result<Vec<_>, _>>()
                .expect("remaining entries");
            assert_eq!(after.len(), 1, "runtime remaining population");
            assert_eq!(after[0].file_name(), ORPHAN_NAME);
            assert!(orphan.is_dir());
            assert_eq!(std::fs::read_dir(&orphan).expect("orphan inventory").count(), 0);
        }
        recovered += 1;
    }
    assert_eq!(recovered, 2);
}

#[cfg(unix)]
#[test]
fn interrupted_backup_preserves_unexpected_child_and_symlink_until_repaired() {
    let mut recovered = 0;
    for symlink in [false, true] {
        let fixture = detached_replay_fixture();
        git2::Repository::open(&fixture.staged)
            .expect("staged repository")
            .set_head("refs/heads/feature")
            .expect("registered branch");
        let backup = interrupt_backup_before_identity(&fixture);
        let victim = tempfile::tempdir().expect("unrelated directory");
        let child = if symlink {
            std::fs::remove_dir(&backup).expect("remove empty backup directory");
            std::os::unix::fs::symlink(victim.path(), &backup).expect("replacement backup symlink");
            victim.path().join("keep")
        } else {
            backup.join("keep")
        };
        std::fs::write(&child, b"retained").expect("unexpected child");
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let before = fixture.repo.worktrees().expect("registered worktrees").len();
        assert_eq!(before, 1);
        let result = git_engine::prune_worktrees(repo_path).expect("independent recovery outcome");
        assert_recovery_requires_attention(&result);
        assert_eq!(std::fs::read(&child).expect("retained child"), b"retained");
        assert!(fixture.record.exists());
        assert!(fixture.pointer.exists());
        assert_eq!(fixture.repo.worktrees().expect("retained registration").len(), before);
        if symlink {
            assert!(std::fs::symlink_metadata(&backup).expect("retained symlink").is_symlink());
            std::fs::remove_file(&backup).expect("remove replacement symlink");
            std::fs::create_dir(&backup).expect("restore empty backup directory");
        } else {
            std::fs::remove_file(&child).expect("remove unexpected child");
        }
        let retry = git_engine::prune_worktrees(repo_path).expect("retry recovered backup");
        assert_eq!(retry.cleanup_recovery.len(), 1);
        assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert_eq!(
            std::fs::read(fixture.checkout.join("tracked")).expect("restored file"),
            b"tracked"
        );
        assert!(!backup.exists());
        assert!(!fixture.record.exists());
        assert!(!fixture.pointer.exists());
        if symlink {
            assert_eq!(std::fs::read(&child).expect("unrelated child retained"), b"retained");
        }
        recovered += 1;
    }
    assert_eq!(recovered, 2);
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
#[test]
fn untrusted_merge_cleanup_scope_preserves_missing_registration_after_forged_paths() {
    let fixture = detached_replay_fixture();
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("recorded cleanup journal"))
            .expect("valid journal JSON");
    journal["version"] = serde_json::json!(u8::MAX);
    journal["checkout"] = serde_json::json!(fixture._checkout_root.path().join("forged"));
    journal["branch_ref"] = serde_json::json!("refs/heads/forged");
    std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("forged journal JSON"))
        .expect("replace journal fields");
    let registrations = fixture.repo.worktrees().expect("registered worktrees");
    assert_eq!(registrations.len(), 1, "runtime registration population");
    assert!(!fixture.checkout.exists());
    assert!(fixture.staged.join("tracked").is_file());

    let repo_path =
        fixture.repo.workdir().expect("repository workdir").to_str().expect("repository path");
    let result =
        git_engine::prune_worktrees(repo_path).expect("recovery failure is reported independently");
    assert_recovery_requires_attention(&result);
    assert!(result.pruned_registrations.is_empty());
    assert_eq!(fixture.repo.worktrees().expect("reserved registration").len(), registrations.len());
    assert!(fixture.repo.find_worktree("feature").is_ok());
    assert!(fixture.staged.join("tracked").is_file());
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());

    let error = git_engine::remove_worktree(
        repo_path,
        fixture.checkout.to_str().expect("checkout path"),
        0,
    )
    .expect_err("untrusted scope reserves missing checkout");
    assert!(matches!(error, shared_errors::Error::MergeCleanupRecovery { .. }));
    assert_eq!(
        fixture.repo.worktrees().expect("registration remains after refusal").len(),
        registrations.len()
    );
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
fn restore_replay_fixture_checkout(fixture: &DetachedReplayFixture) {
    std::fs::rename(&fixture.staged, &fixture.checkout).expect("restore existing checkout");
    let linked = git2::Repository::open(&fixture.checkout).expect("restored repository");
    linked.set_head("refs/heads/feature").expect("reattach feature");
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
fn corrupt_pointer_with_valid_companion_reserves_only_its_existing_checkout() {
    let fixture = detached_replay_fixture();
    restore_replay_fixture_checkout(&fixture);
    std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
    let unrelated =
        fixture._checkout_root.path().canonicalize().expect("checkout root").join("unrelated");
    let commit = fixture.repo.head().expect("HEAD").peel_to_commit().expect("commit");
    let branch = fixture.repo.branch("unrelated", &commit, false).expect("unrelated branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree("unrelated", &unrelated, Some(&options)).expect("unrelated checkout");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 2);
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let removed = git_engine::remove_worktree(repo_path, unrelated.to_str().expect("path"), 0)
        .expect("validated companion proves unrelated removal safe");
    assert_eq!(removed.cleanup_recovery.len(), 1);
    assert_eq!(
        removed.cleanup_recovery[0].status,
        shared_types::StagedPathStatus::RequiresAttention
    );
    assert!(!unrelated.exists());
    assert_eq!(std::fs::read(fixture.checkout.join("tracked")).expect("retained file"), b"tracked");
    assert_eq!(fixture.repo.worktrees().expect("retained registration").len(), population - 1);
    assert!(fixture.pointer.is_file());
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn corrupt_pointer_without_companion_preserves_missing_checkout() {
    let fixture = detached_replay_fixture();
    let intent = fixture.repo.commondir().join(format!(
        "{TEST_STAGING_INTENT_PREFIX}{}.json",
        fixture.staging.file_name().expect("staging name").to_string_lossy()
    ));
    std::fs::remove_file(&intent).expect("missing companion intent");
    std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 1);
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let error = git_engine::remove_worktree(repo_path, fixture.checkout.to_str().expect("path"), 0)
        .expect_err("unknown scope protects missing checkout");
    assert_cleanup_recovery_cause(&error, &fixture.pointer, "cleanup record JSON decoding", true);
    assert!(fixture.staged.join("tracked").is_file());
    assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
    assert_eq!(fixture.repo.worktrees().expect("retained registration").len(), population);
}

#[cfg(unix)]
#[test]
fn cleanup_pointer_open_failure_preserves_os_cause_and_actual_path() {
    let fixture = detached_replay_fixture();
    restore_replay_fixture_checkout(&fixture);
    let original = fixture.pointer.with_extension("saved");
    std::fs::rename(&fixture.pointer, &original).expect("save pointer");
    std::os::unix::fs::symlink(&original, &fixture.pointer).expect("untrusted pointer symlink");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 1);
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let error = git_engine::remove_worktree(repo_path, fixture.checkout.to_str().expect("path"), 0)
        .expect_err("NOFOLLOW pointer failure protects checkout");
    assert_cleanup_recovery_cause(
        &error,
        &fixture.pointer,
        "cleanup record open without following symlinks",
        false,
    );
    assert!(fixture.checkout.join("tracked").is_file());
    assert_eq!(fixture.repo.worktrees().expect("retained registration").len(), population);
    assert!(std::fs::symlink_metadata(&fixture.pointer).expect("preserved pointer").is_symlink());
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
#[test]
fn detached_stale_cleanup_allows_unrelated_removal_modes_and_reserves_claimed_branch() {
    let mut checked = 0;
    for with_branch in [false, true] {
        let fixture = detached_replay_fixture();
        let mut journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                .expect("JSON");
        journal["version"] = serde_json::json!(u8::MAX);
        std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("stale JSON"))
            .expect("stale journal");
        let head = fixture.repo.head().expect("HEAD");
        let commit = head.peel_to_commit().expect("commit");
        let branch = fixture.repo.branch("unrelated", &commit, false).expect("unrelated branch");
        let unrelated =
            fixture._checkout_root.path().canonicalize().expect("root").join("unrelated");
        let mut options = git2::WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        fixture.repo.worktree("unrelated", &unrelated, Some(&options)).expect("unrelated checkout");
        let population = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(population, 2);
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let result = if with_branch {
            let request = shared_types::WorktreeRemoveWithBranchRequest {
                worktree_path: unrelated.to_str().expect("path").to_owned(),
                branch_name: "unrelated".to_owned(),
            };
            git_engine::remove_worktree_with_branch(
                repo_path,
                &request,
                0,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("unrelated branch removal")
            .cleanup_recovery
        } else {
            git_engine::remove_worktree(repo_path, unrelated.to_str().expect("path"), 0)
                .expect("unrelated checkout removal")
                .cleanup_recovery
        };
        assert_eq!(result.len(), 1);
        assert!(!unrelated.exists());
        assert_eq!(fixture.repo.worktrees().expect("reserved registration").len(), population - 1);
        assert_eq!(
            fixture.repo.find_branch("unrelated", git2::BranchType::Local).is_ok(),
            !with_branch
        );
        assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
        assert!(fixture.staged.join("tracked").is_file());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[cfg(unix)]
fn attached_cleanup_removal_fixture()
-> (DetachedReplayFixture, std::path::PathBuf, shared_types::WorktreeRemoveWithBranchRequest) {
    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged)
        .expect("staged repository")
        .set_head("refs/heads/feature")
        .expect("attach staged branch");
    let head = fixture.repo.head().expect("integration HEAD");
    let commit = head.peel_to_commit().expect("integration commit");
    let branch = fixture.repo.branch("unrelated", &commit, false).expect("unrelated branch");
    let unrelated = fixture._checkout_root.path().canonicalize().expect("root").join("unrelated");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree("unrelated", &unrelated, Some(&options)).expect("unrelated checkout");
    drop(branch);
    drop(commit);
    drop(head);
    let request = shared_types::WorktreeRemoveWithBranchRequest {
        worktree_path: unrelated.to_str().expect("path").to_owned(),
        branch_name: "unrelated".to_owned(),
    };
    (fixture, unrelated, request)
}

#[cfg(unix)]
#[test]
fn remove_with_branch_reports_cleanup_completed_during_reservation_preflight() {
    let (fixture, unrelated, request) = attached_cleanup_removal_fixture();
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 2);
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");

    let result = git_engine::remove_worktree_with_branch(
        repo_path,
        &request,
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("remove independently bound branch after cleanup replay");

    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert_eq!(result.cleanup_recovery[0].path, fixture.pointer.to_str().expect("pointer path"));
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!fixture.pointer.exists());
    assert!(!fixture.record.exists());
    assert!(!unrelated.exists());
    assert!(fixture.repo.find_branch("unrelated", git2::BranchType::Local).is_err());
    assert_eq!(fixture.repo.worktrees().expect("remaining registrations").len(), population - 1);
}

#[cfg(unix)]
#[test]
fn remove_with_branch_preserves_independently_bound_missing_cleanup_checkout() {
    let mut removed = 0;
    for corrupt_pointer in [true, false] {
        let (fixture, unrelated, request) = attached_cleanup_removal_fixture();
        if corrupt_pointer {
            std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
        } else {
            let mut record: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                    .expect("journal JSON");
            record["version"] = serde_json::json!(u8::MAX);
            std::fs::write(&fixture.record, serde_json::to_vec(&record).expect("stale JSON"))
                .expect("stale journal");
        }
        let pointer = std::fs::read(&fixture.pointer).expect("pointer bytes");
        let journal = std::fs::read(&fixture.record).expect("journal bytes");
        let population = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(population, 2);
        let tip = fixture
            .repo
            .find_branch("unrelated", git2::BranchType::Local)
            .expect("target branch")
            .get()
            .target()
            .expect("target tip");
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let ordinary = git_engine::delete_branch(
            repo_path,
            &shared_types::BranchDeleteRequest {
                branch_name: request.branch_name.clone(),
                force: true,
                expected_tip_oid: Some(tip.to_string()),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect_err("ordinary branch deletion keeps the unavailable-worktree guard");
        assert!(
            matches!(ordinary, shared_errors::Error::Git { operation: "delete_branch", detail }
            if detail.contains("worktree reservation state could not be verified")
                && detail.contains("the worktree directory is missing"))
        );
        assert!(unrelated.join("tracked").is_file());

        let result = git_engine::remove_worktree_with_branch(
            repo_path,
            &request,
            0,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("proven unrelated missing cleanup does not block removal");

        assert_eq!(result.cleanup_recovery.len(), 1);
        let outcome = &result.cleanup_recovery[0];
        assert_eq!(outcome.path, fixture.pointer.to_str().expect("pointer path"));
        assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
        assert_eq!(outcome.error_code.as_deref(), Some("merge_cleanup_recovery"));
        assert_eq!(outcome.recovery_command.len(), 5);
        assert!(!unrelated.exists());
        assert!(fixture.repo.find_branch("unrelated", git2::BranchType::Local).is_err());
        assert_eq!(fixture.repo.worktrees().expect("retained registration").len(), population - 1);
        assert!(fixture.repo.find_worktree("feature").is_ok());
        assert_eq!(
            fixture
                .repo
                .find_branch("feature", git2::BranchType::Local)
                .expect("reserved branch")
                .get()
                .target(),
            Some(tip)
        );
        assert!(!fixture.checkout.exists());
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("retained content"),
            b"tracked"
        );
        assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), pointer);
        assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), journal);
        removed += 1;
    }
    assert_eq!(removed, 2);
}

#[cfg(unix)]
#[test]
fn remove_with_branch_ignores_unrelated_missing_worktree_reservations() {
    let (fixture, unrelated, request) = attached_cleanup_removal_fixture();
    std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
    let commit = fixture.repo.head().expect("HEAD").peel_to_commit().expect("commit");
    let branch = fixture.repo.branch("unrecorded", &commit, false).expect("unrecorded branch");
    let missing = fixture._checkout_root.path().canonicalize().expect("root").join("unrecorded");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree("unrecorded", &missing, Some(&options)).expect("unrecorded checkout");
    std::fs::remove_dir_all(&missing).expect("missing checkout");
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 3);
    let tip = commit.id();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");

    let result = git_engine::remove_worktree_with_branch(
        repo_path,
        &request,
        0,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("unrelated missing worktree does not block branch removal");

    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(
        result.cleanup_recovery[0].status,
        shared_types::StagedPathStatus::RequiresAttention
    );
    assert!(!unrelated.exists());
    assert!(fixture.repo.find_branch("unrelated", git2::BranchType::Local).is_err());
    assert_eq!(
        fixture
            .repo
            .find_branch("unrecorded", git2::BranchType::Local)
            .expect("unrelated missing branch")
            .get()
            .target(),
        Some(tip)
    );
    assert!(fixture.repo.find_worktree("unrecorded").is_ok());
    assert!(fixture.repo.find_worktree("feature").is_ok());
    assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), population - 1);
    assert_eq!(
        std::fs::read(fixture.staged.join("tracked")).expect("retained staged content"),
        b"tracked"
    );
}

#[cfg(unix)]
#[test]
fn remove_with_branch_refuses_unbound_cleanup_reservations() {
    const UNUSED_BRANCH: &str = "unoccupied";
    #[derive(Debug)]
    enum InvalidEvidence {
        MissingIntent,
        MalformedJournal,
        MalformedHead,
        DetachedHead,
        MissingAdminLink,
        MissingCommonLink,
        MissingCommonLinkSameBranch,
        MissingCommonLinkSameCheckout,
        SymlinkAdmin,
        MissingHead,
        SymlinkHead,
    }
    let mut checked = 0;
    for evidence in [
        InvalidEvidence::MissingIntent,
        InvalidEvidence::MalformedJournal,
        InvalidEvidence::MalformedHead,
        InvalidEvidence::DetachedHead,
        InvalidEvidence::MissingAdminLink,
        InvalidEvidence::MissingCommonLink,
        InvalidEvidence::MissingCommonLinkSameBranch,
        InvalidEvidence::MissingCommonLinkSameCheckout,
        InvalidEvidence::SymlinkAdmin,
        InvalidEvidence::MissingHead,
        InvalidEvidence::SymlinkHead,
    ] {
        let (fixture, unrelated, request) = attached_cleanup_removal_fixture();
        std::fs::write(&fixture.pointer, b"{").expect("corrupt pointer");
        let linked = git2::Repository::open(&fixture.staged).expect("staged repository");
        let admin_root = fixture.repo.commondir().join("worktrees");
        let population =
            std::fs::read_dir(&admin_root).expect("administrative registrations").count();
        assert_eq!(population, 2);
        let ambiguous = match evidence {
            InvalidEvidence::MissingIntent => {
                let intent = fixture.repo.commondir().join(format!(
                    "{TEST_STAGING_INTENT_PREFIX}{}.json",
                    fixture.staging.file_name().expect("staging name").to_str().expect("UTF-8")
                ));
                std::fs::remove_file(intent).expect("missing companion intent");
                false
            }
            InvalidEvidence::MalformedJournal => {
                std::fs::write(&fixture.record, b"{").expect("malformed journal");
                false
            }
            InvalidEvidence::MalformedHead => {
                std::fs::write(linked.path().join("HEAD"), b"not a reference")
                    .expect("malformed HEAD");
                true
            }
            InvalidEvidence::DetachedHead => {
                let tip = linked.head().expect("HEAD").target().expect("tip");
                linked.set_head_detached(tip).expect("detached staged HEAD");
                false
            }
            InvalidEvidence::MissingAdminLink => {
                std::fs::remove_file(linked.path().join("gitdir")).expect("missing admin link");
                true
            }
            InvalidEvidence::MissingCommonLink => {
                std::fs::remove_file(linked.path().join("commondir")).expect("missing common link");
                false
            }
            InvalidEvidence::MissingCommonLinkSameBranch => {
                std::fs::remove_file(linked.path().join("commondir")).expect("missing common link");
                std::fs::write(linked.path().join("HEAD"), b"ref: refs/heads/unrelated\n")
                    .expect("target branch reservation");
                true
            }
            InvalidEvidence::MissingCommonLinkSameCheckout => {
                std::fs::remove_file(linked.path().join("commondir")).expect("missing common link");
                std::fs::write(
                    linked.path().join("gitdir"),
                    unrelated.join(".git").to_str().expect("target checkout path"),
                )
                .expect("target checkout reservation");
                true
            }
            InvalidEvidence::SymlinkAdmin => {
                let saved = fixture._checkout_root.path().join("displaced-admin");
                let admin = admin_root.join(linked.path().file_name().expect("admin name"));
                std::fs::rename(&admin, &saved).expect("displaced admin directory");
                std::fs::remove_file(saved.join("gitdir")).expect("missing admin link");
                std::os::unix::fs::symlink(saved, &admin).expect("symlink admin directory");
                true
            }
            InvalidEvidence::MissingHead => {
                std::fs::remove_file(linked.path().join("HEAD")).expect("missing HEAD");
                true
            }
            InvalidEvidence::SymlinkHead => {
                let head = linked.path().join("HEAD");
                let saved = fixture._checkout_root.path().join("displaced-head");
                std::fs::rename(&head, &saved).expect("displaced HEAD");
                std::os::unix::fs::symlink(saved, head).expect("symlink HEAD");
                true
            }
        };
        let raw_names: std::collections::BTreeSet<_> = std::fs::read_dir(&admin_root)
            .expect("raw administrative reservations")
            .map(|entry| entry.expect("administrative entry").file_name())
            .collect();
        assert_eq!(raw_names.len(), population, "{evidence:?}");
        assert_eq!(
            raw_names,
            [std::ffi::OsString::from("feature"), std::ffi::OsString::from("unrelated")]
                .into_iter()
                .collect(),
            "{evidence:?}"
        );
        let visible_names: std::collections::BTreeSet<_> = fixture
            .repo
            .worktrees()
            .expect("libgit2-visible registrations")
            .iter()
            .map(|name| name.expect("valid registration name").to_owned())
            .collect();
        let omitted = matches!(
            &evidence,
            InvalidEvidence::MissingAdminLink
                | InvalidEvidence::MissingCommonLink
                | InvalidEvidence::MissingCommonLinkSameBranch
                | InvalidEvidence::MissingCommonLinkSameCheckout
                | InvalidEvidence::SymlinkAdmin
                | InvalidEvidence::MissingHead
        );
        assert_eq!(visible_names.len(), population - usize::from(omitted), "{evidence:?}");
        assert!(visible_names.contains("unrelated"), "{evidence:?}");
        assert_eq!(visible_names.contains("feature"), !omitted, "{evidence:?}");
        let tip = fixture
            .repo
            .find_branch("unrelated", git2::BranchType::Local)
            .expect("target branch")
            .get()
            .target();
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");

        if matches!(&evidence, InvalidEvidence::MissingCommonLink) {
            let listed = git_engine::list_worktrees(repo_path).expect("listed reservations");
            assert_eq!(listed.len(), population + 1);
            let omitted_admin = admin_root.join("feature");
            let reservation = listed
                .iter()
                .find(|worktree| std::path::Path::new(&worktree.path) == omitted_admin)
                .expect("omitted administrative reservation remains listed");
            assert_eq!(reservation.branch_name, None);
            assert_eq!(reservation.head_oid, None);
            assert_eq!(
                reservation.unavailable_reason,
                Some(shared_types::WorktreeUnavailableReason::InvalidRepository)
            );
            assert!(!reservation.prunable);
            let commit = fixture.repo.find_commit(tip.expect("target tip")).expect("commit");
            fixture.repo.branch(UNUSED_BRANCH, &commit, false).expect("unused branch");
            let error = git_engine::delete_branch(
                repo_path,
                &shared_types::BranchDeleteRequest {
                    branch_name: UNUSED_BRANCH.to_owned(),
                    force: true,
                    expected_tip_oid: Some(commit.id().to_string()),
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect_err("ordinary deletion requires verified reservations");
            assert!(
                matches!(
                    &error,
                    shared_errors::Error::Git { operation: "delete_branch", detail }
                        if detail == UNVERIFIED_INVALID_REPOSITORY
                ),
                "{error:?}"
            );
            assert_eq!(
                fixture
                    .repo
                    .find_branch(UNUSED_BRANCH, git2::BranchType::Local)
                    .expect("preserved unused branch")
                    .get()
                    .target(),
                tip
            );
        }

        git_engine::remove_worktree(repo_path, fixture.checkout.to_str().expect("path"), 0)
            .expect_err("unbound cleanup evidence protects its missing checkout");
        if ambiguous {
            let error = git_engine::remove_worktree_with_branch(
                repo_path,
                &request,
                0,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect_err("unidentified branch reservation refuses branch deletion");
            assert!(
                matches!(&error, shared_errors::Error::MergeCleanupRecovery { .. }),
                "{evidence:?}: {error:?}; raw={raw_names:?}; visible={visible_names:?}"
            );
            assert!(unrelated.join("tracked").is_file());
            assert_eq!(
                fixture
                    .repo
                    .find_branch("unrelated", git2::BranchType::Local)
                    .expect("preserved unrelated branch")
                    .get()
                    .target(),
                tip
            );
            assert_eq!(
                std::fs::read_dir(&admin_root).expect("retained registrations").count(),
                population
            );
        } else {
            let result = git_engine::remove_worktree_with_branch(
                repo_path,
                &request,
                0,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            );
            assert!(result.is_ok(), "{evidence:?}: {result:?}");
            let result = result.expect("independently bound unrelated checkout is removable");
            assert!(!result.cleanup_recovery.is_empty());
            let pending = result
                .cleanup_recovery
                .iter()
                .find(|outcome| outcome.path == fixture.pointer.to_str().expect("pointer path"))
                .expect("pending cleanup outcome");
            assert_eq!(pending.status, shared_types::StagedPathStatus::RequiresAttention);
            assert_eq!(pending.error_code.as_deref(), Some("merge_cleanup_recovery"));
            assert_eq!(pending.recovery_command.len(), 5);
            assert!(!unrelated.exists());
            assert!(fixture.repo.find_branch("unrelated", git2::BranchType::Local).is_err());
            assert_eq!(
                std::fs::read_dir(&admin_root).expect("retained registrations").count(),
                population - 1
            );
        }
        assert_eq!(
            fixture
                .repo
                .find_branch("feature", git2::BranchType::Local)
                .expect("preserved branch")
                .get()
                .target(),
            tip
        );
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("retained staged content"),
            b"tracked"
        );
        assert_eq!(std::fs::read(&fixture.pointer).expect("retained pointer"), b"{");
        checked += 1;
    }
    assert_eq!(checked, 11);
}

#[cfg(unix)]
#[test]
fn unknown_cleanup_scope_requires_intact_attached_checkout_links() {
    const STATE_OPERATION: &str = "state";
    const INVALID_METADATA_FILE: &str = "worktree metadata file is not a regular file";
    const CLEANUP_REPLAY: &str = "pending cleanup replay";
    const JSON_DECODE: &str = "cleanup record JSON decoding";
    #[derive(Debug)]
    enum InvalidCheckout {
        MissingAdminLink,
        MismatchedAdminLink,
        SymlinkAdminLink,
        DetachedHead,
    }
    let mut refused = 0;
    for invalid in [
        InvalidCheckout::MissingAdminLink,
        InvalidCheckout::MismatchedAdminLink,
        InvalidCheckout::SymlinkAdminLink,
        InvalidCheckout::DetachedHead,
    ] {
        let fixture = detached_replay_fixture();
        restore_replay_fixture_checkout(&fixture);
        std::fs::write(&fixture.record, b"{").expect("unknown journal scope");
        let linked = git2::Repository::open(&fixture.checkout).expect("linked checkout");
        let admin_link = linked.path().join("gitdir");
        let registrations = fixture.repo.worktrees().expect("registrations").len();
        assert_eq!(registrations, 1);
        match invalid {
            InvalidCheckout::MissingAdminLink => {
                std::fs::remove_file(&admin_link).expect("missing administrative link");
            }
            InvalidCheckout::MismatchedAdminLink => {
                std::fs::write(&admin_link, fixture.repo.path().as_os_str().as_encoded_bytes())
                    .expect("mismatched administrative link");
            }
            InvalidCheckout::SymlinkAdminLink => {
                let saved = admin_link.with_extension("saved");
                std::fs::rename(&admin_link, &saved).expect("save administrative link");
                std::os::unix::fs::symlink(saved, &admin_link)
                    .expect("symlink administrative link");
            }
            InvalidCheckout::DetachedHead => {
                linked
                    .set_head_detached(linked.head().expect("HEAD").target().expect("tip"))
                    .expect("detached checkout");
            }
        }
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let error =
            git_engine::remove_worktree(repo_path, fixture.checkout.to_str().expect("path"), 0)
                .expect_err("unknown scope requires intact attached checkout");
        match invalid {
            InvalidCheckout::MissingAdminLink => assert!(
                matches!(&error, shared_errors::Error::WorktreeNotAWorkingTree { worktree_path }
                    if std::path::Path::new(worktree_path) == fixture.checkout),
                "{invalid:?}: {error:?}"
            ),
            InvalidCheckout::MismatchedAdminLink => assert!(
                matches!(&error, shared_errors::Error::Worktree { operation, detail }
                    if *operation == STATE_OPERATION && detail == INVALID_METADATA_FILE),
                "{invalid:?}: {error:?}"
            ),
            InvalidCheckout::SymlinkAdminLink | InvalidCheckout::DetachedHead => {
                assert!(
                    matches!(&error, shared_errors::Error::MergeCleanupRecovery { path, check, .. }
                        if path == &fixture.pointer && check.to_string() == CLEANUP_REPLAY),
                    "{invalid:?}: {error:?}"
                );
                assert_cleanup_recovery_cause(&error, &fixture.record, JSON_DECODE, true);
            }
        }
        assert_eq!(
            std::fs::read(fixture.checkout.join("tracked")).expect("retained file"),
            b"tracked"
        );
        assert!(linked.path().is_dir());
        assert!(fixture.repo.find_branch("feature", git2::BranchType::Local).is_ok());
        assert_eq!(std::fs::read(&fixture.record).expect("retained journal"), b"{");
        assert!(fixture.pointer.is_file());
        refused += 1;
    }
    assert_eq!(refused, 4);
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
fn merge_cleanup_changed_backup_with_missing_or_changed_retained_file_has_typed_cause() {
    for state in [
        "missing-parent",
        "missing-file",
        "directory",
        "symlink",
        "parent-file",
        "parent-symlink",
        "backup-directory",
        "backup-symlink",
        "backup-parent-file",
        "backup-parent-symlink",
    ] {
        let fixture = linked_replay_fixture_with_interruption(true);
        let backup = fixture.backup_staging.join("recovery");
        std::fs::rename(&fixture.recovery, &fixture.checkout).expect("restore checkout");
        std::fs::remove_dir(fixture.quarantine.as_ref().expect("quarantine"))
            .expect("remove empty quarantine");
        std::fs::create_dir(backup.join("nested")).expect("backup parent");
        let changed = backup.join("nested/file");
        std::fs::write(&changed, b"original").expect("backup file");
        let mut journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
                .expect("JSON");
        let mut entries: Vec<SnapshotEntry> =
            serde_json::from_value(journal["backup"]["snapshot"].clone()).expect("snapshot");
        entries.push(SnapshotEntry::new("nested".into(), SnapshotKind::Directory));
        entries.push(SnapshotEntry::new("nested/file".into(), SnapshotKind::File));
        record_entries(&backup, &mut entries);
        journal["backup"]["snapshot"] = serde_json::to_value(entries).expect("snapshot");
        journal["quarantine"] = serde_json::Value::Null;
        std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("JSON"))
            .expect("journal");
        std::fs::write(&changed, b"changed backup data").expect("change recorded metadata");
        if !matches!(state, "missing-parent" | "parent-file" | "parent-symlink") {
            std::fs::create_dir(fixture.checkout.join("nested")).expect("retained parent");
        }
        let retained = fixture.checkout.join("nested/file");
        if state == "directory" {
            std::fs::create_dir(&retained).expect("retained directory");
        } else if state == "symlink" {
            std::os::unix::fs::symlink("../tracked", &retained).expect("retained symlink");
        }
        match state {
            "parent-file" => {
                std::fs::write(fixture.checkout.join("nested"), b"parent file")
                    .expect("retained parent file");
            }
            "parent-symlink" => {
                std::os::unix::fs::symlink(".", fixture.checkout.join("nested"))
                    .expect("retained parent symlink");
            }
            "backup-directory" | "backup-symlink" => {
                std::fs::remove_file(&changed).expect("remove backup file");
                if state == "backup-directory" {
                    std::fs::create_dir(&changed).expect("backup directory");
                } else {
                    std::os::unix::fs::symlink("../tracked", &changed).expect("backup symlink");
                }
            }
            "backup-parent-file" | "backup-parent-symlink" => {
                std::fs::remove_dir_all(backup.join("nested")).expect("remove backup parent");
                if state == "backup-parent-file" {
                    std::fs::write(backup.join("nested"), b"parent file")
                        .expect("backup parent file");
                } else {
                    std::os::unix::fs::symlink(".", backup.join("nested"))
                        .expect("backup parent symlink");
                }
            }
            _ => {}
        }
        let error = git_engine::remove_worktree(
            fixture.repo.workdir().expect("workdir").to_str().expect("path"),
            fixture.checkout.to_str().expect("checkout path"),
            0,
        )
        .expect_err("changed backup blocks replay");
        let mut cause = Some(&error as &(dyn std::error::Error + 'static));
        let mut typed = false;
        while let Some(error) = cause {
            if matches!(error.downcast_ref::<shared_errors::Error>(),
                Some(shared_errors::Error::MergeCleanupEntryChanged { path })
                    if path == std::path::Path::new("nested/file"))
            {
                typed = true;
            }
            cause = error.source();
        }
        assert!(typed, "{state}: {error}");
        let result = git_engine::prune_worktrees(
            fixture.repo.workdir().expect("workdir").to_str().expect("path"),
        )
        .expect("reported replay failure");
        assert_eq!(result.cleanup_recovery.len(), 1);
        let outcome = &result.cleanup_recovery[0];
        assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
        assert_eq!(
            &outcome.recovery_command[5..],
            &["--abandon-cleanup", fixture.pointer.to_str().expect("pointer")]
        );
        match state {
            "backup-directory" => assert!(changed.is_dir()),
            "backup-symlink" => {
                assert_eq!(
                    std::fs::read_link(changed).expect("backup symlink"),
                    std::path::Path::new("../tracked")
                );
            }
            "backup-parent-file" => {
                assert_eq!(
                    std::fs::read(backup.join("nested")).expect("backup parent file"),
                    b"parent file"
                );
            }
            "backup-parent-symlink" => {
                assert_eq!(
                    std::fs::read_link(backup.join("nested")).expect("backup parent symlink"),
                    std::path::Path::new(".")
                );
            }
            _ => {
                assert_eq!(std::fs::read(changed).expect("retained backup"), b"changed backup data")
            }
        }
        assert_eq!(
            std::fs::read(backup.join("tracked")).expect("retained backup data"),
            b"tracked"
        );
        assert!(fixture.record.is_file());
        assert!(fixture.pointer.is_file());
    }
}

#[cfg(unix)]
#[test]
fn merge_cleanup_retries_backup_parent_removal_after_unexpected_child_is_repaired() {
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
    let late = fixture.backup_staging.join("late");
    std::fs::write(&late, b"keep").expect("unexpected backup staging child");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repo_path).expect("pending backup staging cleanup");
    assert_recovery_requires_attention(&result);
    assert!(!fixture.backup_staging.join("recovery").exists());
    assert_eq!(std::fs::read(&late).expect("preserved late file"), b"keep");
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
    std::fs::remove_file(&late).expect("repair staging child");
    let retry = git_engine::prune_worktrees(repo_path).expect("finish backup staging cleanup");
    assert_eq!(retry.cleanup_recovery.len(), 1);
    assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert_eq!(fixture.repo.worktrees().expect("remaining registrations").len(), population - 1);
    assert!(!fixture.checkout.exists());
    assert!(!fixture.backup_staging.exists());
    assert!(!fixture.staging.exists());
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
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
fn merge_cleanup_changed_recovery_entry_names_cause_and_offers_abandonment() {
    let fixture = linked_replay_fixture_with_interruption(true);
    let changed = fixture.recovery.join("tracked");
    std::fs::write(&changed, b"changed recovery data").expect("change recorded metadata");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repo_path).expect("reported replay failure");
    assert_eq!(result.cleanup_recovery.len(), 1);
    let outcome = &result.cleanup_recovery[0];
    assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
    assert!(outcome.detail.as_ref().expect("entry cause").contains("tracked"));
    assert_eq!(
        &outcome.recovery_command[5..],
        &["--abandon-cleanup", fixture.pointer.to_str().expect("pointer")]
    );
    let error = git_engine::remove_worktree(
        repo_path,
        fixture.checkout.to_str().expect("checkout path"),
        0,
    )
    .expect_err("pending replay cause");
    let mut cause = Some(&error as &(dyn std::error::Error + 'static));
    let mut typed = false;
    while let Some(error) = cause {
        if matches!(error.downcast_ref::<shared_errors::Error>(),
            Some(shared_errors::Error::MergeCleanupEntryChanged { path }) if path.ends_with("tracked"))
        {
            typed = true;
        }
        cause = error.source();
    }
    assert!(typed, "metadata mismatch remains a typed cause through replay wrappers");
    git_engine::abandon_merge_cleanup(repo_path, &fixture.pointer)
        .expect("abandon changed snapshot");
    assert_eq!(std::fs::read(changed).expect("retained changed entry"), b"changed recovery data");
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
fn merge_cleanup_conflicting_records_offer_repairs_that_allow_the_advised_retry() {
    use std::os::unix::fs::MetadataExt;

    let mut cases = 0;
    for conflicting_archive in [false, true] {
        let fixture = detached_replay_fixture();
        let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
        let original_pointer = std::fs::read(&fixture.pointer).expect("trusted pointer copy");
        let archive = fixture.record.with_extension("abandoned");
        let advice = if conflicting_archive {
            std::fs::copy(&fixture.record, &archive).expect("conflicting archive copy");
            assert_ne!(
                std::fs::metadata(&archive).expect("archive").ino(),
                std::fs::metadata(&fixture.record).expect("journal").ino()
            );
            "move the conflicting .abandoned archive aside before retrying"
        } else {
            let mut pointer: serde_json::Value =
                serde_json::from_slice(&original_pointer).expect("pointer JSON");
            pointer["staging_identity"] = serde_json::json!([0, 0]);
            std::fs::write(
                &fixture.pointer,
                serde_json::to_vec(&pointer).expect("changed pointer"),
            )
            .expect("pointer disagreement");
            "restore the matching pointer and journal from a trusted copy before retrying"
        };
        let result = git_engine::prune_worktrees(repo_path).expect("report conflict");
        assert_eq!(result.cleanup_recovery.len(), 1);
        let outcome = &result.cleanup_recovery[0];
        assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
        assert!(outcome.detail.as_deref().expect("repair advice").contains(advice));
        assert_eq!(outcome.recovery_command, ["gv", "--repo", repo_path, "worktree", "prune"]);
        git_engine::abandon_merge_cleanup(repo_path, &fixture.pointer)
            .expect_err("conflicting records cannot be abandoned");
        assert!(fixture.record.is_file());
        assert!(fixture.pointer.is_file());
        assert_eq!(
            std::fs::read(fixture.staged.join("tracked")).expect("retained data"),
            b"tracked"
        );
        if conflicting_archive {
            let retained = archive.with_extension("retained");
            std::fs::rename(&archive, &retained).expect("follow archive advice");
            assert!(retained.is_file());
        } else {
            std::fs::write(&fixture.pointer, &original_pointer).expect("follow pointer advice");
        }
        let retry = git_engine::prune_worktrees(&outcome.recovery_command[2])
            .expect("follow the advised worktree prune command");
        assert_eq!(retry.cleanup_recovery.len(), 1);
        assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert!(!fixture.record.exists());
        assert!(!fixture.pointer.exists());
        assert_eq!(
            std::fs::read(fixture.checkout.join("tracked")).expect("restored data"),
            b"tracked"
        );
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_preflight_skips_lone_intent_until_replay() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::rename(&fixture.staged, &fixture.checkout).expect("restore unstaged checkout");
    std::fs::remove_dir(&fixture.staging).expect("no staging directory yet");
    std::fs::remove_file(&fixture.record).expect("no journal yet");
    std::fs::remove_file(&fixture.pointer).expect("no published pointer yet");
    let intent = fixture.pointer.with_file_name(
        fixture
            .pointer
            .file_name()
            .expect("pointer name")
            .to_str()
            .expect("UTF8")
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    assert!(intent.is_file());
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    assert_eq!(preflight.check("unbound", false).expect("unbound candidate unblocked"), None);
    assert_eq!(preflight.into_cleanup_recovery().len(), 0);
    assert!(intent.is_file(), "preflight remains read-only");
    let replay = git_engine::prune_worktrees(repo_path).expect("replay unpublished intent");
    assert_eq!(replay.cleanup_recovery.len(), 1);
    assert_eq!(replay.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!intent.exists());
    assert_eq!(std::fs::read(fixture.checkout.join("tracked")).expect("retained data"), b"tracked");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_pruned_backup_refuses_invalid_gitlink() {
    const GITLINK: &str = "cleanup checkout gitlink matches its registered admin directory";
    let fixture = linked_replay_fixture();
    let population = fixture.repo.worktrees().expect("registrations").len();
    assert_eq!(population, 1);
    fixture
        .repo
        .find_worktree("feature")
        .expect("registration")
        .prune(None)
        .expect("prune backup registration");
    let backup = fixture.backup_staging.join("recovery");
    fixture
        .repo
        .find_reference("refs/heads/feature")
        .expect("branch")
        .delete()
        .expect("delete branch");
    std::fs::write(backup.join(".git"), b"invalid gitlink").expect("invalid backup gitlink");
    let result = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("path"),
    )
    .expect("independent recovery outcomes");
    assert_eq!(result.cleanup_recovery.len(), 1);
    let outcome = &result.cleanup_recovery[0];
    assert_eq!(outcome.path, fixture.pointer.to_str().expect("pointer path"));
    assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
    assert_eq!(outcome.error_code.as_deref(), Some("merge_cleanup_recovery"));
    let detail = outcome.detail.as_deref().expect("replay and discovery causes");
    assert_eq!(detail.matches(GITLINK).count(), 2);
    assert!(detail.contains("pending cleanup ownership discovery"));
    assert!(detail.contains(backup.join(".git").to_str().expect("gitlink path")));
    assert!(matches!(
        fixture.repo.find_reference("refs/heads/feature"),
        Err(error) if error.code() == git2::ErrorCode::NotFound
    ));
    assert_eq!(fixture.repo.worktrees().expect("remaining registrations").len(), population - 1);
    assert_eq!(std::fs::read(backup.join("tracked")).expect("retained backup"), b"tracked");
    assert!(!fixture.checkout.exists());
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_discards_pruned_orphan_with_surviving_branch() {
    let fixture = linked_replay_fixture();
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), 1);
    fixture.repo.find_worktree("feature").expect("registration").prune(None).expect("prune");
    std::fs::remove_dir_all(fixture.backup_staging.join("recovery")).expect("lost backup");
    assert!(!fixture.checkout.exists());
    assert!(!fixture.staging.join("checkout").exists());
    assert!(!fixture.recovery.exists());
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repo_path).expect("discard orphaned journal");
    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
    assert!(fixture.repo.find_reference("refs/heads/feature").is_ok());
    let retry = git_engine::prune_worktrees(repo_path).expect("retry has no orphaned journal");
    assert_eq!(retry.cleanup_recovery.len(), 0);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_lone_intent_discovery_failure_is_reported() {
    const SCOPE_DISCOVERY: &str = "pending cleanup ownership discovery";
    let fixture = detached_replay_fixture();
    std::fs::remove_file(&fixture.pointer).expect("unpublished pointer");
    let intent = fixture.pointer.with_file_name(
        fixture
            .pointer
            .file_name()
            .expect("pointer name")
            .to_str()
            .expect("UTF8")
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    std::fs::write(&intent, b"{").expect("malformed intent");
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    let error = preflight.check("feature", false).expect_err("unverified intent refuses");
    assert_cleanup_recovery_cause(&error, &intent, SCOPE_DISCOVERY, true);
    let result = git_engine::prune_worktrees(repo_path).expect("recovery outcomes");
    assert_eq!(result.cleanup_recovery.len(), 1);
    let outcome = &result.cleanup_recovery[0];
    assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
    assert_eq!(outcome.error_code.as_deref(), Some("merge_cleanup_recovery"));
    let detail = outcome.detail.as_deref().expect("retained causes");
    assert!(detail.contains("cleanup record JSON decoding"));
    assert!(detail.contains(SCOPE_DISCOVERY));
    assert_eq!(std::fs::read(&intent).expect("retained intent"), b"{");
    assert_eq!(std::fs::read(fixture.staged.join("tracked")).expect("retained data"), b"tracked");
    assert!(fixture.record.is_file());
    assert!(!fixture.checkout.exists());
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
fn merge_cleanup_journalless_pointer_names_foreign_staging_and_retry_works() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::rename(&fixture.staged, &fixture.checkout).expect("restored checkout");
    let retained = fixture.staging.with_extension("retained");
    std::fs::rename(&fixture.staging, &retained).expect("keep original inode alive");
    std::fs::create_dir(&fixture.staging).expect("foreign staging directory");
    let foreign = fixture.staging.join("user-data");
    std::fs::write(&foreign, b"keep").expect("foreign data");
    std::fs::remove_file(&fixture.record).expect("journal already removed");
    let result = git_engine::prune_worktrees(repo_path).expect("report stale pointer");
    assert_eq!(result.cleanup_recovery.len(), 1);
    let outcome = &result.cleanup_recovery[0];
    assert_eq!(outcome.status, shared_types::StagedPathStatus::RequiresAttention);
    assert_eq!(outcome.recovery_command, ["gv", "--repo", repo_path, "worktree", "prune"]);
    let detail = outcome.detail.as_deref().expect("actionable advice");
    assert!(detail.contains("move the foreign staging directory aside"), "{detail}");
    assert!(detail.contains(fixture.staging.to_str().expect("staging path")), "{detail}");
    assert_eq!(std::fs::read(&foreign).expect("foreign data retained"), b"keep");
    let moved = fixture.staging.with_extension("foreign");
    std::fs::rename(&fixture.staging, &moved).expect("follow advice");
    let retry = git_engine::prune_worktrees(&outcome.recovery_command[2]).expect("advised retry");
    assert_eq!(retry.cleanup_recovery.len(), 1);
    assert_eq!(retry.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!fixture.pointer.exists());
    assert_eq!(std::fs::read(moved.join("user-data")).expect("retained foreign copy"), b"keep");
}

#[cfg(unix)]
#[test]
fn merge_cleanup_lone_intent_advice_abandons_the_journal_without_a_pointer() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::remove_file(&fixture.pointer).expect("pointer not published");
    let intent = fixture.pointer.with_file_name(
        fixture
            .pointer
            .file_name()
            .expect("pointer name")
            .to_str()
            .expect("UTF8")
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    std::fs::create_dir(&fixture.checkout).expect("foreign checkout");
    std::fs::write(fixture.checkout.join("keep"), b"foreign").expect("foreign contents");
    for preflight in [true, false] {
        let outcomes = if preflight {
            git_engine::BranchCleanupPreflight::prepare(repo_path)
                .expect("preflight")
                .into_cleanup_recovery()
        } else {
            git_engine::prune_worktrees(repo_path).expect("replay").cleanup_recovery
        };
        assert_eq!(outcomes.len(), 1);
        assert_eq!(
            outcomes[0].recovery_command,
            [
                "gv",
                "--repo",
                repo_path,
                "worktree",
                "prune",
                "--abandon-cleanup",
                intent.to_str().expect("intent path")
            ]
        );
    }
    let abandoned = git_engine::abandon_merge_cleanup(repo_path, &intent).expect("advice succeeds");
    assert_eq!(abandoned.status, shared_types::StagedPathStatus::Completed);
    assert!(!intent.exists());
    assert!(!fixture.record.exists());
    assert!(fixture.record.with_extension("abandoned").is_file());
    assert_eq!(std::fs::read(fixture.staged.join("tracked")).expect("saved checkout"), b"tracked");
    assert_eq!(std::fs::read(fixture.checkout.join("keep")).expect("foreign checkout"), b"foreign");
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
fn merge_cleanup_lone_intent_resumes_abandonment_after_journal_removal() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::remove_file(&fixture.pointer).expect("unpublished pointer");
    let intent = fixture.pointer.with_file_name(
        fixture
            .pointer
            .file_name()
            .expect("pointer name")
            .to_str()
            .expect("UTF8")
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    let archive = fixture.record.with_extension("abandoned");
    std::fs::hard_link(&fixture.record, &archive).expect("journal archived");
    std::fs::remove_file(&fixture.record).expect("interrupted abandonment");
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    let outcomes = preflight.into_cleanup_recovery();
    assert_eq!(outcomes.len(), 1, "archived journal is published recovery state");
    assert_eq!(outcomes[0].status, shared_types::StagedPathStatus::RequiresAttention);
    let replay = git_engine::prune_worktrees(repo_path).expect("resume abandonment");
    assert_eq!(replay.cleanup_recovery.len(), 1);
    assert_eq!(replay.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(
        replay.cleanup_recovery[0]
            .detail
            .as_deref()
            .expect("retention advice")
            .contains("Replay abandoned; recovery copies kept")
    );
    assert!(!intent.exists());
    assert!(archive.is_file());
    assert_eq!(
        std::fs::read(fixture.staged.join("tracked")).expect("recovery copy retained"),
        b"tracked"
    );
    let retry = git_engine::prune_worktrees(repo_path).expect("no remaining intent");
    assert_eq!(retry.cleanup_recovery.len(), 0);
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
fn merge_cleanup_normal_teardown_preserves_metadata_added_to_the_backup() {
    let root = tempfile::tempdir().expect("fixture root");
    let repo = git2::Repository::init(root.path().join("repo")).expect("repository");
    let checkout = root.path().join("checkout");
    create_registered_cleanup_checkout(&repo, &checkout);
    let tip = repo.find_reference("refs/heads/feature").expect("feature").target().expect("tip");
    let candidate = git_engine::MergeCleanupCandidate {
        branch_name: "feature".to_owned(),
        tip_oid: tip.to_string(),
    };
    let repo_path = repo.workdir().expect("workdir").to_str().expect("path");
    let mut metadata = None;
    let mut journal = None;
    let error = git_engine::cleanup_branch_with_recovery_move(
        repo_path,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |phase, staging| {
            if phase == git_engine::MergeCleanupMovePhase::RecoveryMoved {
                let path = git_engine::merge_cleanup_journal_path(staging)?;
                let record: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&path)?).expect("journal JSON");
                let backup =
                    std::path::Path::new(record["backup"]["path"].as_str().expect("backup path"));
                let file = backup.join(APPLEDOUBLE_METADATA);
                std::fs::write(&file, b"user data in backup metadata")?;
                metadata = Some(file);
                journal = Some(path);
            }
            Ok(())
        },
    )
    .expect_err("backup metadata requires manual disposition");
    let metadata = metadata.expect("callback wrote metadata");
    assert_eq!(
        std::fs::read(&metadata).expect("retained backup metadata"),
        b"user data in backup metadata"
    );
    assert!(error.to_string().contains(metadata.to_str().expect("metadata path")), "{error}");
    assert!(error.to_string().contains("remove it manually"), "{error}");
    assert!(journal.expect("journal path").is_file());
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
fn merge_cleanup_quarantine_appledouble_advice_names_the_original_relative_path() {
    let (fixture, numbered) = fixture_with_directory_in_numbered_quarantine();
    let metadata = numbered.join("._notes");
    std::fs::write(&metadata, b"resource fork").expect("unrecorded AppleDouble");
    let result = git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
        .expect("report AppleDouble");
    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(
        result.cleanup_recovery[0].status,
        shared_types::StagedPathStatus::RequiresAttention
    );
    let detail = result.cleanup_recovery[0].detail.as_deref().expect("actionable advice");
    assert!(detail.contains(metadata.to_str().expect("physical path")), "{detail}");
    assert!(detail.contains("original relative path: crates/._notes"), "{detail}");
    assert!(detail.contains("remove it manually"), "{detail}");
    assert_eq!(std::fs::read(&metadata).expect("retained resource fork"), b"resource fork");
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_snapshot_accepts_recorded_finder_files() {
    let mut cases = 0;
    for name in [FINDER_METADATA, "._notes"] {
        let fixture = vanished_quarantine_fixture_over(
            &[],
            &[(TRACKED_FILE, TRACKED_BYTES), (name, FINDER_RECORDED_BYTES)],
        );
        let result =
            git_engine::prune_worktrees(fixture.repo_path.to_str().expect("repository path"))
                .expect("replay recorded Finder file");
        assert_eq!(result.cleanup_recovery.len(), 1);
        assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
        assert!(!fixture.record.exists());
        assert!(!fixture.staging.exists());
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_finder_directory_and_symlink_require_recording() {
    let mut cases = 0;
    for name in [FINDER_METADATA, "._notes"] {
        for directory in [false, true] {
            for recorded in [false, true] {
                let fixture = detached_replay_fixture();
                let recovery = fixture.staging.join("recovery");
                std::fs::rename(&fixture.staged, &recovery).expect("recovery checkout");
                let metadata = recovery.join(name);
                let kind = if directory {
                    std::fs::create_dir(&metadata).expect("metadata-named directory");
                    SnapshotKind::Directory
                } else {
                    std::os::unix::fs::symlink("tracked", &metadata)
                        .expect("metadata-named symlink");
                    SnapshotKind::Symlink
                };
                let mut entries = vec![
                    SnapshotEntry::new(".git".into(), SnapshotKind::File),
                    SnapshotEntry::new("tracked".into(), SnapshotKind::File),
                ];
                if recorded {
                    entries.push(SnapshotEntry::new(name.into(), kind));
                }
                record_entries(&recovery, &mut entries);
                let mut phases = 0;
                let result = git_engine::remove_merge_cleanup_snapshot_with(
                    &recovery,
                    None,
                    &entries,
                    |_, _| {
                        phases += 1;
                        Ok(())
                    },
                );
                cases += 1;
                if recorded {
                    assert!(result.is_ok(), "recorded {name}, directory={directory}: {result:?}");
                    assert_eq!(phases, 2);
                    assert!(!recovery.exists());
                    continue;
                }
                let error = result.expect_err("unrecorded Finder directory or symlink");
                assert_eq!(phases, 1);
                assert!(
                    error.to_string().contains(metadata.to_str().expect("metadata path")),
                    "{error}"
                );
                assert!(fixture.record.is_file());
                assert!(std::fs::symlink_metadata(&metadata).is_ok());
                assert_eq!(
                    std::fs::read(recovery.join("tracked")).expect("retained checkout"),
                    b"tracked"
                );
            }
        }
    }
    assert_eq!(cases, 8);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_root_appledouble_survives_completed_replay() {
    let fixture = detached_replay_fixture();
    let root = fixture.staging.parent().expect("staging root");
    let metadata = root.join("._notes");
    std::fs::write(&metadata, b"resource fork").expect("root AppleDouble");
    let repository = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    let result = git_engine::prune_worktrees(repository).expect("retain root AppleDouble");
    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(!fixture.record.exists());
    assert!(!fixture.pointer.exists());
    assert_eq!(std::fs::read(&metadata).expect("resource fork retained"), b"resource fork");
    let retry = git_engine::prune_worktrees(repository).expect("no remaining cleanup");
    assert_eq!(retry.cleanup_recovery.len(), 0);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_preflight_reports_foreign_intent_even_without_a_journal() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::remove_file(&fixture.pointer).expect("unpublished pointer");
    std::fs::remove_file(&fixture.record).expect("unwritten journal");
    let intent = fixture.pointer.with_file_name(
        fixture
            .pointer
            .file_name()
            .expect("pointer name")
            .to_str()
            .expect("UTF8")
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    let original = std::fs::read(&intent).expect("intent bytes");
    let mut record: serde_json::Value = serde_json::from_slice(&original).expect("intent JSON");
    record["repository_identity"] = serde_json::json!(fixture.staging);
    let foreign = serde_json::to_vec(&record).expect("foreign intent JSON");
    std::fs::write(&intent, &foreign).expect("foreign intent");
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    preflight.check("feature", false).expect_err("foreign intent is not unpublished");
    let outcomes = preflight.into_cleanup_recovery();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, shared_types::StagedPathStatus::RequiresAttention);
    assert!(
        outcomes[0]
            .detail
            .as_deref()
            .expect("reason")
            .contains("record belongs to this repository")
    );
    assert_eq!(std::fs::read(&intent).expect("read-only preflight"), foreign);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_lone_intent_preflight_reports_an_unreadable_journal() {
    let fixture = detached_replay_fixture();
    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path");
    std::fs::remove_file(&fixture.pointer).expect("unpublished pointer");
    let saved = std::fs::read(&fixture.record).expect("trusted journal");
    std::fs::remove_file(&fixture.record).expect("replace journal");
    std::fs::create_dir(&fixture.record).expect("unreadable journal type");
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path).expect("preflight");
    preflight.check("feature", false).expect_err("unreadable journal is not unpublished");
    let outcomes = preflight.into_cleanup_recovery();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, shared_types::StagedPathStatus::RequiresAttention);
    assert!(
        outcomes[0].detail.as_deref().expect("journal reason").contains("record is a regular file")
    );
    assert!(fixture.record.is_dir());
    std::fs::remove_dir(&fixture.record).expect("restore file type");
    std::fs::write(&fixture.record, saved).expect("restore trusted journal");
    assert!(fixture.staged.join("tracked").is_file());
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
fn branch_delete_allows_unrelated_missing_detached_checkout_with_pending_cleanup() {
    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged).unwrap().set_head("refs/heads/feature").unwrap();
    for path in [&fixture.record, &fixture.pointer] {
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        record["staging_identity"] = serde_json::json!([0, 0]);
        std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
    }
    let repo = &fixture.repo;
    let tip = repo.refname_to_id("refs/heads/feature").unwrap();
    repo.branch("unrelated", &repo.find_commit(tip).unwrap(), false).unwrap();
    let checkout = fixture._checkout_root.path().join("unrelated");
    repo.worktree("unrelated", &checkout, None).unwrap();
    git2::Repository::open(&checkout).unwrap().set_head_detached(tip).unwrap();
    std::fs::remove_dir_all(&checkout).unwrap();
    let path = repo.workdir().unwrap().to_str().unwrap();
    let worktrees = git_engine::list_worktrees(path).unwrap();
    assert_eq!(worktrees.len(), 3);
    assert_eq!(
        worktrees.iter().filter(|worktree| worktree.unavailable_reason.is_some()).count(),
        2
    );
    let record = std::fs::read(&fixture.record).unwrap();

    let request = shared_types::BranchDeleteRequest {
        branch_name: "unrelated".to_owned(),
        force: true,
        expected_tip_oid: Some(tip.to_string()),
    };
    git_engine::delete_branch(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited)
        .unwrap();

    assert_eq!(
        repo.find_branch("unrelated", git2::BranchType::Local).err().unwrap().code(),
        git2::ErrorCode::NotFound
    );
    assert_eq!(repo.refname_to_id("refs/heads/feature").unwrap(), tip);
    assert_eq!(std::fs::read(&fixture.record).unwrap(), record);
    assert!(fixture.staged.join("tracked").is_file());
    let intent = std::path::PathBuf::from(
        fixture
            .pointer
            .to_str()
            .unwrap()
            .replace(TEST_JOURNAL_POINTER_PREFIX, TEST_STAGING_INTENT_PREFIX),
    );
    std::fs::write(&intent, b"{").unwrap();
    repo.branch("unrelated", &repo.find_commit(tip).unwrap(), false).unwrap();
    assert!(
        git_engine::delete_branch(path, &request, git_engine::GitEnvironmentPolicy::ScrubInherited)
            .is_err()
    );
    assert_eq!(repo.refname_to_id("refs/heads/unrelated").unwrap(), tip);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_keeps_copies_when_registration_reaches_the_checkout_through_a_symlink() {
    const IDENTITY_CHECK: &str = "checkout device and inode match the record";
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

    assert_recovery_requires_attention(&result);
    let outcome = &result.cleanup_recovery[0];
    assert!(outcome.detail.as_deref().expect("cause").contains(IDENTITY_CHECK));
    assert!(fixture.record.is_file());
    assert!(fixture.pointer.is_file());
    assert_eq!(fixture.repo.worktrees().expect("retained registrations").len(), 1);
}

#[cfg(unix)]
#[test]
fn merge_cleanup_offers_abandonment_when_only_ownership_discovery_requires_it() {
    const QUARANTINE_CHECK: &str = "quarantine staged identity matches the checkout";
    const IDENTITY_CHECK: &str = "checkout device and inode match the record";
    let fixture = linked_replay_fixture();
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), 1);
    std::fs::remove_dir_all(fixture.backup_staging.join("recovery")).expect("lost backup");
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&fixture.record).expect("journal"))
            .expect("valid journal JSON");
    journal["quarantine"] = serde_json::json!({
        "path": fixture.staging.join(TEST_PENDING_QUARANTINE_NAME),
        "staged": [0, 0],
        "quarantine": [0, 0],
    });
    std::fs::write(&fixture.record, serde_json::to_vec(&journal).expect("journal JSON"))
        .expect("foreign quarantine identity");

    let result = git_engine::prune_worktrees(
        fixture.repo.workdir().expect("workdir").to_str().expect("path"),
    )
    .expect("independent recovery outcomes");

    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_recovery_requires_attention(&result);
    let outcome = &result.cleanup_recovery[0];
    let detail = outcome.detail.as_deref().expect("replay and discovery causes");
    assert!(detail.contains(QUARANTINE_CHECK));
    assert!(detail.contains(IDENTITY_CHECK));
    assert_eq!(outcome.recovery_command.len(), 7);
    assert!(fixture.record.is_file());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replay_of_a_registered_staged_checkout_with_a_recovery_copy_is_bounded() {
    const REPLAY_BOUND: std::time::Duration = std::time::Duration::from_secs(60);
    let fixture = detached_replay_fixture();
    git2::Repository::open(&fixture.staged)
        .expect("staged repository")
        .set_head("refs/heads/feature")
        .expect("registered branch");
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), 1);
    let root = fixture.staging.parent().expect("staging root").to_path_buf();
    let recovery_copies = |root: &std::path::Path| {
        std::fs::read_dir(root)
            .expect("staging root entries")
            .filter(|entry| entry.as_ref().expect("entry").path().join("recovery").is_dir())
            .count()
    };
    git_engine::recovery_checkout_with(&fixture.staged, |_| Ok(())).expect("recovery copy");
    assert_eq!(recovery_copies(&root), 1);
    assert!(git_engine::recovery_checkout_with(&fixture.staged, |_| Ok(())).is_err());
    assert_eq!(recovery_copies(&root), 1);

    let repo_path = fixture.repo.workdir().expect("workdir").to_str().expect("path").to_owned();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(git_engine::prune_worktrees(&repo_path)));
    let result = receiver
        .recv_timeout(REPLAY_BOUND)
        .expect("replay must finish within its bound")
        .expect("replay");

    assert_eq!(result.cleanup_recovery.len(), 1);
    assert_eq!(result.cleanup_recovery[0].status, shared_types::StagedPathStatus::Completed);
    assert!(fixture.checkout.join("tracked").is_file());
    assert!(!root.exists());
}
