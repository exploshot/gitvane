#![cfg(test)]

#[cfg(target_os = "macos")]
use super::pinned_repository_config_after_pin;
use super::{
    CORE_SYMLINKS_KEY, FirstParentTreeError, MetadataCause, across_filesystem_enabled,
    core_symlinks_enabled, core_symlinks_enabled_from_config, first_parent_tree, metadata_changed,
    observed_ref_target, open_repository, open_repository_directory, open_repository_worktree,
    repository_directories, subprocess_git_directory, with_repository_binding,
};
#[cfg(unix)]
use super::{MetadataMismatchContext, repository_metadata_mismatch};
use shared_errors::Error;
#[cfg(unix)]
use std::io::Write;
use std::path::Path;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";
const EXPECTED_BOUND_WORKTREE_COUNT: usize = 2;

#[cfg(unix)]
#[test]
fn cached_read_repository_refreshes_external_pack_before_lookup() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let linked = root.path().join("linked");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let initial = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let parent = repository.find_commit(initial).expect("initial lookup");
    let branch = repository.branch("linked", &parent, false).expect("linked branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let path = checkout.to_str().expect("checkout path");
    let admitted = super::repository_metadata(path).expect("admitted metadata");
    let unrefreshed = repository.odb().expect("unrefreshed ODB");

    with_repository_binding(&checkout, &admitted, || {
        super::with_read_repository(path, |_| Ok(()))?;
        let linked_repository = git2::Repository::open(&linked).expect("linked repository");
        let tree = linked_repository.find_tree(tree_id).expect("linked tree");
        let parent = linked_repository.find_commit(initial).expect("linked parent");
        let updated = linked_repository
            .commit(Some("HEAD"), &signature, &signature, "linked update", &tree, &[&parent])
            .expect("linked commit");
        let mut builder = linked_repository.packbuilder().expect("pack builder");
        builder.insert_object(updated, None).expect("pack commit");
        let mut pack = git2::Buf::new();
        builder.write_buf(&mut pack).expect("pack bytes");
        let linked_odb = linked_repository.odb().expect("linked ODB");
        let mut writer = linked_odb.packwriter().expect("pack writer");
        writer.write_all(&pack).expect("write pack");
        writer.commit().expect("commit pack");
        let oid = updated.to_string();
        std::fs::remove_file(repository.path().join("objects").join(&oid[..2]).join(&oid[2..]))
            .expect("remove loose commit");

        assert!(!unrefreshed.exists_ext(updated, git2::OdbLookupFlags::NO_REFRESH));
        let visible = super::with_read_repository(path, |cached| {
            let odb = cached.odb().expect("cached ODB");
            Ok(odb.exists_ext(updated, git2::OdbLookupFlags::NO_REFRESH))
        })?;
        assert!(visible);
        Ok(())
    })
    .expect("cached read refreshes external pack");
}
#[cfg(unix)]
const OBJECT_SWAP_FILE: &str = "object-swap.txt";
#[cfg(unix)]
const OBJECT_SWAP_ORIGINAL: &[u8] = b"original content\n";
#[cfg(unix)]
const OBJECT_SWAP_REPLACEMENT: &[u8] = b"replacement content\n";
#[cfg(unix)]
const OBJECT_ID_DIRECTORY_HEX_LENGTH: usize = 2;
#[cfg(unix)]
const LOCAL_CHECK_PINNED_BLOB: &[u8] = b"pinned cache object";
#[cfg(unix)]
const LOCAL_CHECK_NEW_BLOB: &[u8] = b"new cache object";
#[cfg(unix)]
const LOCAL_CHECK_TEST_REF: &str = "refs/remotes/origin/HEAD";
#[cfg(unix)]
const LOCAL_CHECK_TEST_URL: &str = "file:///pinned-cache";
const GIT_DIR_SELECTION_TEST_ENV: &str = "GITVANE_GIT_DIR_SELECTION_TEST";
const GIT_DIR_SELECTION_TEST_NAME: &str =
    "repository::tests::bound_open_accepts_git_dir_selection_with_different_inferred_workdir";
const ISOLATED_TEST_MARKER: &str = "1";
const SELECTED_REMOTE_NAME: &str = "origin";
const SELECTED_REMOTE_URL: &str = "https://example.test/selected.git";
const CONFLICT_CONFIG_OPERATION: &str = "repo_config";
const CONFLICT_SYMLINK_OPERATION: &str = "core_symlinks";
const DIFF_CONFIG_OPERATION: &str = "diff_count_config";
#[cfg(unix)]
const EXPECTED_METADATA_MISMATCH_CONTEXTS: usize = 3;
#[cfg(unix)]
const EXPECTED_METADATA_MISMATCH_CHECKS_PER_CONTEXT: usize = 4;
#[cfg(target_os = "macos")]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 61;
#[cfg(all(unix, not(target_os = "macos")))]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 59;
#[cfg(not(unix))]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 42;
const EXPECTED_FIRST_PARENT_TREE_CASES: usize = 3;
const FILE_MODE: i32 = 0o100644;
const FIRST_PARENT_TREE_FILE: &str = "first-parent.txt";
const SECOND_PARENT_TREE_FILE: &str = "second-parent.txt";

fn assert_metadata_mismatch_detail(
    result: Result<(), Error>,
    cause: &str,
    role: &str,
    path: &Path,
) {
    let error = match result {
        Err(error) => error,
        other => panic!("expected metadata validation error, got {other:?}"),
    };
    assert_eq!(error.to_string(), "The repository changed on disk; reopen it.");
    assert!(!error.to_string().contains(cause));
    match error {
        Error::RepositoryMetadataChanged { role: actual_role, path: actual_path } => {
            assert_eq!(actual_role, role);
            assert_eq!(actual_path.as_path(), path);
        }
        other => panic!("expected typed metadata error, got {other:?}"),
    }
}

fn assert_repository_metadata_changed<T>(result: Result<T, Error>, role: &str, path: &Path) {
    match result {
        Err(Error::RepositoryMetadataChanged { role: actual_role, path: actual_path }) => {
            assert_eq!(actual_role, role);
            assert_eq!(actual_path.as_path(), path);
        }
        Err(error) => panic!("expected repository metadata change, got {error:?}"),
        Ok(_) => panic!("expected repository metadata change"),
    }
}

#[test]
fn first_parent_tree_selects_empty_root_and_first_parent_for_other_commits() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let root_tree_id =
        repository.treebuilder(None).expect("root tree builder").write().expect("root tree id");
    let root_tree = repository.find_tree(root_tree_id).expect("root tree");
    let root_oid = repository
        .commit(None, &signature, &signature, "root", &root_tree, &[])
        .expect("root commit");
    let root = repository.find_commit(root_oid).expect("root");
    let mut first_builder = repository.treebuilder(Some(&root_tree)).expect("first tree builder");
    let first_blob = repository.blob(FIRST_PARENT_TREE_FILE.as_bytes()).expect("first blob");
    first_builder.insert(FIRST_PARENT_TREE_FILE, first_blob, FILE_MODE).expect("first entry");
    let first_tree_id = first_builder.write().expect("first tree id");
    let first_tree = repository.find_tree(first_tree_id).expect("first tree");
    let first_oid = repository
        .commit(None, &signature, &signature, "first", &first_tree, &[&root])
        .expect("first commit");
    let first = repository.find_commit(first_oid).expect("first");
    let mut second_builder = repository.treebuilder(Some(&root_tree)).expect("second tree builder");
    let second_blob = repository.blob(SECOND_PARENT_TREE_FILE.as_bytes()).expect("second blob");
    second_builder.insert(SECOND_PARENT_TREE_FILE, second_blob, FILE_MODE).expect("second entry");
    let second_tree_id = second_builder.write().expect("second tree id");
    let second_tree = repository.find_tree(second_tree_id).expect("second tree");
    let second_oid = repository
        .commit(None, &signature, &signature, "second", &second_tree, &[&root])
        .expect("second commit");
    let second = repository.find_commit(second_oid).expect("second");
    let merge_oid = repository
        .commit(None, &signature, &signature, "merge", &first_tree, &[&first, &second])
        .expect("merge commit");
    let merge = repository.find_commit(merge_oid).expect("merge");
    let cases = [(&root, None), (&first, Some(root_tree_id)), (&merge, Some(first_tree_id))];
    assert_eq!(cases.len(), EXPECTED_FIRST_PARENT_TREE_CASES);
    for (commit, expected_tree_id) in cases {
        let selected = first_parent_tree(commit).map_err(|error| match error {
            FirstParentTreeError::Parent(error) | FirstParentTreeError::Tree(error) => error,
        });
        assert_eq!(selected.expect("first parent tree").map(|tree| tree.id()), expected_tree_id);
    }
}

#[cfg(unix)]
#[test]
fn repository_metadata_mismatch_identifies_each_guard_and_path_role() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let expected = repository_directories(&repository).expect("repository metadata");
    let changed_gitdir = root.path().join("changed-gitdir");
    let changed_common = root.path().join("changed-common");
    let observed_worktree = root.path().join("observed-worktree");
    let contexts = [
        (
            MetadataMismatchContext::RegisteredWorktree,
            [
                "RegisteredWorktreeGitdirMetadataIdentity",
                "RegisteredWorktreeCommonMetadataIdentity",
                "RegisteredWorktreeWorktreeMetadataIdentity",
            ],
        ),
        (
            MetadataMismatchContext::WorktreeBinding,
            [
                "WorktreeBindingGitdirMetadataIdentity",
                "WorktreeBindingCommonMetadataIdentity",
                "WorktreeBindingWorktreeMetadataIdentity",
            ],
        ),
        (
            MetadataMismatchContext::Subprocess,
            [
                "SubprocessGitdirMetadataIdentity",
                "SubprocessCommonMetadataIdentity",
                "SubprocessWorktreeMetadataIdentity",
            ],
        ),
    ];
    assert_eq!(contexts.len(), EXPECTED_METADATA_MISMATCH_CONTEXTS);

    let mut checked = 0;
    for (context, [gitdir_cause, common_cause, worktree_cause]) in contexts {
        let mut actual = expected.clone();
        actual.gitdir = changed_gitdir.clone();
        assert_metadata_mismatch_detail(
            repository_metadata_mismatch(
                context,
                &actual,
                &expected,
                Some(&observed_worktree),
                &checkout,
            ),
            gitdir_cause,
            "Git directory",
            &changed_gitdir,
        );
        checked += 1;

        let mut actual = expected.clone();
        actual.common = changed_common.clone();
        assert_metadata_mismatch_detail(
            repository_metadata_mismatch(
                context,
                &actual,
                &expected,
                Some(&observed_worktree),
                &checkout,
            ),
            common_cause,
            "common directory",
            &changed_common,
        );
        checked += 1;

        let mut actual = expected.clone();
        actual.workdir_identity = None;
        assert_metadata_mismatch_detail(
            repository_metadata_mismatch(
                context,
                &actual,
                &expected,
                Some(&observed_worktree),
                &checkout,
            ),
            worktree_cause,
            "worktree",
            &observed_worktree,
        );
        checked += 1;

        assert_metadata_mismatch_detail(
            repository_metadata_mismatch(context, &actual, &expected, None, &checkout),
            worktree_cause,
            "worktree",
            &checkout,
        );
        checked += 1;
    }
    assert_eq!(
        checked,
        EXPECTED_METADATA_MISMATCH_CONTEXTS * EXPECTED_METADATA_MISMATCH_CHECKS_PER_CONTEXT
    );
}

#[test]
fn metadata_causes_identify_role_and_checked_path() {
    let checked_path = Path::new("/checked/metadata/path");
    let cases = [
        #[cfg(unix)]
        (MetadataCause::CacheObjectKind, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheObjectWritingPlatform, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CachePathDirectoryIdentity, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheVerificationPlatform, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheReadDatabasePlatform, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheReferenceWritingPlatform, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CacheReferenceName, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CacheReferenceComponents, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheRemoteWritingPlatform, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CacheRemoteUrl, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheOpenPlatform, "cache directory"),
        #[cfg(not(unix))]
        (MetadataCause::CacheCreatePlatform, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CreatedCacheDirectoryIdentity, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CacheRepositoryKind, "cache directory"),
        #[cfg(unix)]
        (MetadataCause::CacheObjectFanoutIdentity, "object fanout directory"),
        #[cfg(unix)]
        (MetadataCause::CacheObjectsDirectoryIdentity, "objects directory"),
        #[cfg(unix)]
        (MetadataCause::WriteGuardObjectsDirectoryIdentity, "objects directory"),
        #[cfg(unix)]
        (MetadataCause::CacheGitdirIdentity, "Git directory"),
        #[cfg(unix)]
        (MetadataCause::WriteGuardGitdirIdentity, "Git directory"),
        (MetadataCause::BoundRepositoryGitdirIdentity, "Git directory"),
        (MetadataCause::BoundBareCheckoutGitdirPath, "Git directory"),
        (MetadataCause::BoundBareCheckoutGitdirIdentity, "Git directory"),
        (MetadataCause::BoundCheckoutGitdirPath, "Git directory"),
        (MetadataCause::BoundCheckoutGitdirIdentity, "Git directory"),
        #[cfg(not(target_os = "macos"))]
        (MetadataCause::PinnedRepositoryGitdirIdentity, "Git directory"),
        #[cfg(unix)]
        (MetadataCause::SelectedGitdirIdentity, "Git directory"),
        #[cfg(unix)]
        (MetadataCause::LinkedGitdirIdentity, "Git directory"),
        #[cfg(unix)]
        (MetadataCause::SequencerRepositoryGitdirPath, "Git directory"),
        (MetadataCause::RegisteredWorktreeGitdirMetadataIdentity, "Git directory"),
        (MetadataCause::WorktreeBindingGitdirMetadataIdentity, "Git directory"),
        (MetadataCause::SubprocessGitdirMetadataIdentity, "Git directory"),
        #[cfg(unix)]
        (MetadataCause::CacheCommonDirectoryIdentity, "common directory"),
        #[cfg(unix)]
        (MetadataCause::WriteGuardCommonDirectoryIdentity, "common directory"),
        (MetadataCause::BoundRepositoryCommonPath, "common directory"),
        (MetadataCause::BoundRepositoryCommonIdentity, "common directory"),
        #[cfg(not(target_os = "macos"))]
        (MetadataCause::PinnedRepositoryCommonIdentity, "common directory"),
        #[cfg(target_os = "macos")]
        (MetadataCause::PinnedCommonDirectoryIdentity, "common directory"),
        #[cfg(unix)]
        (MetadataCause::SequencerRepositoryCommonPath, "common directory"),
        (MetadataCause::RegisteredWorktreeCommonMetadataIdentity, "common directory"),
        (MetadataCause::RegisteredWorktreeCommonIdentity, "common directory"),
        (MetadataCause::WorktreeBindingCommonMetadataIdentity, "common directory"),
        (MetadataCause::SubprocessCommonMetadataIdentity, "common directory"),
        #[cfg(unix)]
        (MetadataCause::WriteGuardCheckoutDirectoryIdentity, "worktree"),
        (MetadataCause::BindingWorkdirMetadataIdentity, "worktree"),
        (MetadataCause::BoundBareCheckoutKind, "worktree"),
        (MetadataCause::BoundRepositoryWorkdirMissing, "worktree"),
        (MetadataCause::BoundCheckoutWorkdirPath, "worktree"),
        (MetadataCause::BoundCheckoutWorkdirIdentity, "worktree"),
        (MetadataCause::BoundWorkdirPathIdentity, "worktree"),
        (MetadataCause::BoundWorkdirInodeIdentity, "worktree"),
        (MetadataCause::OpenedRepositoryBindingPath, "worktree"),
        #[cfg(unix)]
        (MetadataCause::PinnedInputWorkdirIdentity, "worktree"),
        (MetadataCause::AdmittedCheckoutDirectoryIdentity, "worktree"),
        (MetadataCause::AdmittedCheckoutSymlink, "worktree"),
        (MetadataCause::AdmittedCheckoutPathIdentity, "worktree"),
        #[cfg(unix)]
        (MetadataCause::SequencerDirectoryIdentity, "worktree"),
        #[cfg(unix)]
        (MetadataCause::SequencerRepositoryWorktreeIdentity, "worktree"),
        #[cfg(unix)]
        (MetadataCause::SequencerDirectoryIdentityAfterOperation, "worktree"),
        #[cfg(not(unix))]
        (MetadataCause::SequencerPlatform, "worktree"),
        (MetadataCause::RegisteredWorktreePathIdentity, "worktree"),
        (MetadataCause::RegisteredWorktreeWorktreeMetadataIdentity, "worktree"),
        #[cfg(unix)]
        (MetadataCause::RegisteredWorktreeDirectoryIdentityAfterOperation, "worktree"),
        (MetadataCause::WorktreeBindingWorktreeMetadataIdentity, "worktree"),
        (MetadataCause::WorktreeBindingPath, "worktree"),
        (MetadataCause::WorktreeBindingDirectoryIdentity, "worktree"),
        (MetadataCause::SubprocessWorktreeMetadataIdentity, "worktree"),
        #[cfg(unix)]
        (MetadataCause::PinnedDescriptorDirectoryType, "pinned directory descriptor"),
        #[cfg(not(unix))]
        (MetadataCause::DirectoryIdentityPlatform, "directory"),
        #[cfg(target_os = "macos")]
        (MetadataCause::PinnedHeadSize, "HEAD file"),
        #[cfg(target_os = "macos")]
        (MetadataCause::PinnedConfigFileIdentity, "config file"),
        #[cfg(unix)]
        (MetadataCause::GitEntryType, "Git directory entry"),
        #[cfg(target_os = "macos")]
        (MetadataCause::PinnedDirectoryIdentity, "pinned directory"),
    ];
    assert_eq!(cases.len(), EXPECTED_METADATA_CAUSE_COUNT);
    let mut observed = std::collections::HashSet::new();
    for (cause, role) in cases {
        let name = format!("{cause:?}");
        assert!(observed.insert(name.clone()), "duplicate cause: {name}");
        assert_metadata_mismatch_detail(
            Err(metadata_changed(cause, checked_path)),
            &name,
            role,
            checked_path,
        );
    }
}

#[cfg(unix)]
#[test]
fn pinned_input_rejects_unrelated_descriptor_as_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let metadata = repository_directories(&repository).expect("repository metadata");
    let workdir_identity = metadata.workdir_identity.expect("worktree identity");
    let binding = super::RepositoryBinding {
        workdir: checkout.clone(),
        resolved_workdir: checkout,
        workdir_identity,
        metadata,
    };
    let unrelated = std::fs::File::open(root.path()).expect("unrelated directory");
    let checked_path = super::pinned_descriptor_path(&unrelated);
    assert_metadata_mismatch_detail(
        super::pinned_gitdir(&unrelated, &binding).map(|_| ()),
        "PinnedInputWorkdirIdentity",
        "worktree",
        &checked_path,
    );
}

#[cfg(unix)]
#[test]
fn pinned_directory_type_reports_descriptor_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let file = std::fs::File::create(root.path().join("ordinary-file")).expect("file");
    let checked_path = super::pinned_descriptor_path(&file);
    assert_metadata_mismatch_detail(
        super::file_identity(&file).map(|_| ()),
        "PinnedDescriptorDirectoryType",
        "pinned directory descriptor",
        &checked_path,
    );
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn pinned_repository_identity_checks_name_each_directory() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let expected = repository_directories(&repository).expect("repository metadata");
    let unrelated_identity = super::directory_identity(root.path()).expect("unrelated identity");

    let mut actual = expected.clone();
    actual.gitdir_identity = unrelated_identity;
    assert_metadata_mismatch_detail(
        super::verify_pinned_repository_identity(&actual, &expected),
        "PinnedRepositoryGitdirIdentity",
        "Git directory",
        actual.gitdir(),
    );

    let mut actual = expected.clone();
    actual.common_identity = unrelated_identity;
    assert_metadata_mismatch_detail(
        super::verify_pinned_repository_identity(&actual, &expected),
        "PinnedRepositoryCommonIdentity",
        "common directory",
        actual.common(),
    );
}

#[cfg(unix)]
#[test]
fn sequencer_repository_metadata_checks_name_each_directory() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let expected = repository_directories(&repository).expect("repository metadata");
    let workdir_identity = expected.workdir_identity.expect("worktree identity");
    let checked_worktree = root.path().join("checked-worktree");
    let mut actual = expected.clone();
    actual.workdir_identity = None;
    assert_metadata_mismatch_detail(
        super::verify_sequencer_repository_metadata(
            &actual,
            Some(&checked_worktree),
            &checkout,
            workdir_identity,
        ),
        "SequencerRepositoryWorktreeIdentity",
        "worktree",
        &checked_worktree,
    );

    let mut actual = expected.clone();
    actual.gitdir = root.path().join("checked-gitdir");
    assert_metadata_mismatch_detail(
        super::verify_sequencer_repository_metadata(
            &actual,
            Some(&checkout),
            &checkout,
            workdir_identity,
        ),
        "SequencerRepositoryGitdirPath",
        "Git directory",
        actual.gitdir(),
    );

    let mut actual = expected;
    actual.common = root.path().join("checked-common");
    assert_metadata_mismatch_detail(
        super::verify_sequencer_repository_metadata(
            &actual,
            Some(&checkout),
            &checkout,
            workdir_identity,
        ),
        "SequencerRepositoryCommonPath",
        "common directory",
        actual.common(),
    );
}

#[test]
fn bound_open_accepts_git_dir_selection_with_different_inferred_workdir() {
    if std::env::var_os(GIT_DIR_SELECTION_TEST_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", GIT_DIR_SELECTION_TEST_NAME, "--nocapture"])
            .env(GIT_DIR_SELECTION_TEST_ENV, ISOLATED_TEST_MARKER)
            .env_remove(super::GIT_DIR_ENV)
            .env_remove(super::GIT_WORK_TREE_ENV)
            .output()
            .expect("isolated test process");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
        return;
    }

    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("selected checkout");
    let inferred = git2::Repository::init(root.path().join("inferred")).expect("Git directory");
    inferred.remote(SELECTED_REMOTE_NAME, SELECTED_REMOTE_URL).expect("selected remote");
    let git_dir = inferred.path().canonicalize().expect("selected Git directory");
    let inferred_workdir = git2::Repository::open(&git_dir)
        .expect("open Git directory")
        .workdir()
        .expect("workdir")
        .to_path_buf();
    assert_ne!(inferred_workdir.canonicalize().expect("inferred workdir"), checkout);

    unsafe { std::env::set_var(super::GIT_DIR_ENV, &git_dir) };
    super::configure_repository_selection(&checkout, true).expect("select Git directory");
    let checkout_text = checkout.to_str().expect("checkout path");
    let admitted = super::repository_metadata(checkout_text).expect("admitted metadata");
    assert_eq!(admitted.gitdir(), git_dir);
    let directory = std::fs::File::open(&checkout).expect("selected checkout directory");
    let unrelated = std::fs::File::open(root.path()).expect("unrelated directory");

    with_repository_binding(&checkout, &admitted, || {
        let repository = open_repository(checkout_text)?;
        assert_eq!(repository.workdir().expect("selected workdir"), checkout);
        assert_eq!(repository.path().canonicalize().expect("opened Git directory"), git_dir);
        let remotes = crate::remotes::list_remotes_pinned(&directory)?;
        assert_eq!(remotes.len(), 1);
        assert_eq!(remotes[0].name, SELECTED_REMOTE_NAME);
        assert_eq!(remotes[0].sanitized_url, SELECTED_REMOTE_URL);
        assert!(matches!(
            crate::remotes::list_remotes_pinned(&unrelated),
            Err(Error::RepositoryMetadataChanged { role: "worktree", .. })
        ));
        Ok(())
    })
    .expect("bound selected checkout");
}
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL: &str = "https://example.test/admitted.git";
#[cfg(target_os = "macos")]
const REPLACEMENT_REMOTE_URL: &str = "https://example.test/replacement.git";
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL_KEY: &str = "remote.origin.url";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_CONFIG: &str = "included.config";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_REMOTE_KEY: &str = "remote.included.url";
#[cfg(target_os = "macos")]
const PINNED_REFRESHED_REMOTE_KEY: &str = "remote.refreshed.url";

#[test]
fn discovery_across_filesystem_accepts_git_boolean_values() {
    for value in ["1", "true", "yes", "on", "TRUE", "Yes", "ON"] {
        assert!(across_filesystem_enabled(value), "{value}");
    }
    for value in ["0", "false", "no", "off", "unknown"] {
        assert!(!across_filesystem_enabled(value), "{value}");
    }
}

#[test]
fn observed_ref_target_preserves_direct_symbolic_missing_and_error_results() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let oid = repository.blob(b"target").expect("blob");
    repository.reference(DIRECT_REF, oid, false, "test").expect("direct reference");
    repository
        .reference_symbolic(SYMBOLIC_REF, DIRECT_REF, false, "test")
        .expect("symbolic reference");

    assert_eq!(
        observed_ref_target(&repository, DIRECT_REF, OPERATION).expect("direct"),
        Some(oid.to_string())
    );
    assert_eq!(observed_ref_target(&repository, SYMBOLIC_REF, OPERATION).expect("symbolic"), None);
    assert_eq!(observed_ref_target(&repository, MISSING_REF, OPERATION).expect("missing"), None);
    let error =
        observed_ref_target(&repository, "invalid ref", OPERATION).expect_err("invalid reference");
    assert!(matches!(error, Error::Git { operation, .. } if operation == OPERATION));
}

#[cfg(unix)]
#[test]
fn local_check_cache_open_refuses_a_symlink_swap_after_pin() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");

    let result = super::open_local_check_cache_repository_with(&cache, |path| {
        std::fs::rename(path, &displaced).expect("displace cache repository");
        std::os::unix::fs::symlink(&outside, path).expect("swap cache path");
        let opened = git2::Repository::open_bare(path).expect("outside repository opens");
        assert_eq!(
            opened.commondir().canonicalize().expect("opened path"),
            outside.canonicalize().expect("outside path")
        );
        Ok(opened)
    });

    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert!(std::fs::symlink_metadata(&cache).expect("cache path").file_type().is_symlink());
}

#[cfg(unix)]
#[test]
fn local_check_cache_init_writes_to_pinned_target_after_symlink_swap() {
    let root = tempfile::tempdir().expect("cache root");
    let destination = root.path().join("staged");
    let target = destination.join("fixture-abcdef");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    std::fs::create_dir(&outside).expect("outside directory");

    let result = super::open_or_create_local_check_cache_repository_with(
        &destination,
        std::ffi::OsStr::new("fixture-abcdef"),
        || {
            std::fs::rename(&target, &displaced).expect("displace target");
            std::os::unix::fs::symlink(&outside, &target).expect("redirect target");
        },
    );

    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert_eq!(std::fs::read_dir(&outside).expect("outside entries").count(), 0);
    assert!(displaced.join("HEAD").is_file());
    assert!(displaced.join("config").is_file());
}

#[cfg(unix)]
#[test]
fn local_check_cache_read_database_stays_pinned_and_ref_updates_guarded() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    let original = git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");
    let oid = original.blob(LOCAL_CHECK_PINNED_BLOB).expect("original blob");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    guarded.attach_pinned_read_database().expect("pinned objects");

    std::fs::rename(&cache, &displaced).expect("displace cache repository");
    std::os::unix::fs::symlink(&outside, &cache).expect("swap cache path");

    assert!(guarded.repository.find_blob(oid).is_ok());
    assert!(
        guarded
            .repository
            .odb()
            .expect("object database")
            .write(git2::ObjectType::Blob, LOCAL_CHECK_NEW_BLOB)
            .is_err()
    );
    let original = git2::Repository::open_bare(&displaced).expect("original repository");
    let redirected = git2::Repository::open_bare(&outside).expect("redirected repository");
    assert!(original.find_blob(oid).is_ok());
    assert!(redirected.find_blob(oid).is_err());

    let result = guarded.update_reference(LOCAL_CHECK_TEST_REF, oid);
    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert!(original.find_reference(LOCAL_CHECK_TEST_REF).is_err());
    assert!(redirected.find_reference(LOCAL_CHECK_TEST_REF).is_err());
}

#[cfg(unix)]
#[test]
fn local_check_cache_metadata_writes_stay_pinned_after_verified_path_swap() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    let original = git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");
    let oid = original.blob(LOCAL_CHECK_PINNED_BLOB).expect("cached blob");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    guarded.verify().expect("verified cache path");

    std::fs::rename(&cache, &displaced).expect("displace cache repository");
    std::os::unix::fs::symlink(&outside, &cache).expect("swap cache path");

    guarded.write_pinned_reference(LOCAL_CHECK_TEST_REF, oid).expect("pinned reference write");
    guarded.write_pinned_remote(LOCAL_CHECK_TEST_URL).expect("pinned config write");

    let original = git2::Repository::open_bare(&displaced).expect("original repository");
    let redirected = git2::Repository::open_bare(&outside).expect("redirected repository");
    assert_eq!(
        original.find_reference(LOCAL_CHECK_TEST_REF).expect("original reference").target(),
        Some(oid)
    );
    assert!(redirected.find_reference(LOCAL_CHECK_TEST_REF).is_err());
    assert_eq!(
        original.find_remote("origin").expect("original remote").url().ok(),
        Some(LOCAL_CHECK_TEST_URL)
    );
    assert!(redirected.find_remote("origin").is_err());
}

#[cfg(unix)]
#[test]
fn local_check_cache_object_write_refuses_fanout_swap_after_pin() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let repository = git2::Repository::init_bare(&cache).expect("cache repository");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    let oid = git2::Oid::hash_object_ext(
        git2::ObjectType::Blob,
        LOCAL_CHECK_NEW_BLOB,
        repository.object_format(),
    )
    .expect("object id");
    let hex = oid.to_string();
    let (prefix, suffix) = hex.split_at(OBJECT_ID_DIRECTORY_HEX_LENGTH);
    let fanout = cache.join("objects").join(prefix);
    let displaced = cache.join("objects").join("displaced");

    let result =
        guarded.write_pinned_object_after_pin(git2::ObjectType::Blob, LOCAL_CHECK_NEW_BLOB, || {
            std::fs::rename(&fanout, &displaced).expect("displace pinned fanout");
            std::fs::create_dir(&fanout).expect("replacement fanout");
        });

    assert_repository_metadata_changed(result, "object fanout directory", &fanout);
    assert!(displaced.join(suffix).is_file());
    assert!(!fanout.join(suffix).exists());
}

#[cfg(unix)]
#[test]
fn bound_subprocess_refuses_replaced_git_directory_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let old_gitdir = root.path().join("old.git");
    std::fs::rename(checkout.join(".git"), &old_gitdir).expect("move admitted gitdir");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");
    assert_eq!(admitted.gitdir(), checkout.join(".git").canonicalize().unwrap());
    let result =
        with_repository_binding(&checkout, &admitted, || subprocess_git_directory(&original));
    assert_repository_metadata_changed(result, "Git directory", &checkout.join(".git"));
}

#[cfg(unix)]
#[test]
fn bound_repository_refuses_resolved_path_mismatch() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let displaced = root.path().join("displaced");
    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    std::fs::rename(&checkout, &displaced).expect("move admitted checkout");
    std::os::unix::fs::symlink(&foreign, &checkout).expect("swap checkout path");
    let result = with_repository_binding(&checkout, &admitted, || {
        super::open_repository(checkout.to_str().expect("checkout path"))
    });
    assert_repository_metadata_changed(result, "worktree", &checkout);
}

#[cfg(unix)]
#[test]
fn bound_repository_admits_registered_linked_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let commit = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("commit");
    let commit = repository.find_commit(commit).expect("commit lookup");
    let branch = repository.branch("linked", &commit, false).expect("branch");
    let linked = root.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let admitted = repository_directories(&repository).expect("admitted metadata");
    let opened = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&linked, OPERATION)
    })
    .expect("registered worktree");
    assert_eq!(opened.workdir(), Some(linked.as_path()));
    let linked_handle = repository.find_worktree("linked").expect("linked handle");
    let reopened = with_repository_binding(&checkout, &admitted, || {
        super::open_repository_from_worktree(&linked_handle, OPERATION)
    })
    .expect("registered worktree handle");
    assert_eq!(reopened.workdir(), Some(linked.as_path()));
    let listed = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::list_worktrees(checkout.to_str().expect("checkout path"))
    })
    .expect("bound worktree listing");
    assert_eq!(listed.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed.iter().all(|record| record.unavailable_reason.is_none()));
    let state = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::get_worktree_state(
            checkout.to_str().expect("checkout path"),
            linked.to_str().expect("linked path"),
        )
    })
    .expect("bound linked worktree state");
    assert!(state.worktree.unavailable_reason.is_none());
    let linked_repo = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repo).expect("linked metadata");
    let listed_from_linked = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::list_worktrees(linked.to_str().expect("linked path"))
    })
    .expect("bound listing from linked worktree");
    assert_eq!(listed_from_linked.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed_from_linked.iter().all(|record| record.unavailable_reason.is_none()));
    let main_state = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::get_worktree_state(
            linked.to_str().expect("linked path"),
            checkout.to_str().expect("checkout path"),
        )
    })
    .expect("bound main worktree state");
    assert!(main_state.worktree.unavailable_reason.is_none());
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("worktree alias");
    let mismatch = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&alias, OPERATION)
    });
    assert_repository_metadata_changed(mismatch, "worktree", &alias);
}

#[cfg(unix)]
#[test]
fn bound_repository_admits_canonical_linked_worktree_registered_through_parent_alias() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("main repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree id");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let actual = root.path().join("actual");
    std::fs::create_dir(&actual).expect("actual parent");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&actual, &alias).expect("parent alias");
    let linked_alias = alias.join("linked");
    repository.worktree("linked", &linked_alias, None).expect("linked worktree");
    let linked = linked_alias.canonicalize().expect("canonical linked worktree");
    let admitted = repository_directories(&repository).expect("main metadata");

    with_repository_binding(&checkout, &admitted, || {
        super::open_repository(linked.to_str().expect("linked path"))
    })
    .expect("canonical linked worktree opens");
    let listed = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::list_worktrees(checkout.to_str().expect("checkout path"))
    })
    .expect("registered worktrees list");
    assert_eq!(listed.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    let linked_record =
        listed.iter().find(|record| record.path == linked.to_str().expect("linked path"));
    assert!(linked_record.is_some_and(|record| record.unavailable_reason.is_none()));
    let alias_result = with_repository_binding(&checkout, &admitted, || {
        super::open_repository(linked_alias.to_str().expect("alias path"))
    });
    assert_repository_metadata_changed(alias_result, "worktree", &linked_alias);
}

#[cfg(unix)]
#[test]
fn bound_repository_open_admits_registered_checkouts_and_refuses_other_paths() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = root.path().join("main");
    let repository = git2::Repository::init(&main).expect("main repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let linked = root.path().join("linked");
    repository.worktree("linked", &linked, None).expect("linked worktree");
    let main_metadata = repository_directories(&repository).expect("main metadata");
    let linked_repository = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repository).expect("linked metadata");

    let opened_linked = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(linked.to_str().expect("linked path"))
    })
    .expect("registered linked checkout");
    assert_eq!(opened_linked.workdir(), Some(linked.as_path()));
    let opened_main = with_repository_binding(&linked, &linked_metadata, || {
        super::open_repository(main.to_str().expect("main path"))
    })
    .expect("registered main checkout");
    assert_eq!(opened_main.workdir(), Some(main.as_path()));

    let alias = root.path().join("linked-alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("linked alias");
    let alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(alias.to_str().expect("alias path"))
    });
    assert_repository_metadata_changed(alias_result, "worktree", &alias);

    let main_alias = root.path().join("main-alias");
    std::os::unix::fs::symlink(&main, &main_alias).expect("main alias");
    let main_alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(main_alias.to_str().expect("main alias path"))
    });
    assert_repository_metadata_changed(main_alias_result, "worktree", &main_alias);

    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    let foreign_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(foreign.to_str().expect("foreign path"))
    });
    assert_repository_metadata_changed(foreign_result, "worktree", &foreign);
}

#[cfg(unix)]
#[test]
fn pinned_object_database_ignores_replaced_objects_directory_during_blob_write() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    std::fs::write(checkout.join(OBJECT_SWAP_FILE), OBJECT_SWAP_ORIGINAL).expect("fixture file");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new(OBJECT_SWAP_FILE)).expect("stage fixture");
    index.write().expect("write fixture index");

    let guard = super::LinkedWorktreeWriteGuard::new(&repository).expect("guard");
    guard.attach_object_database(&repository).expect("pin object database");
    guard.attach_index(&repository).expect("pin index");
    let mut index = repository.index().expect("pinned index");
    let entry =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("staged fixture entry");
    guard.verify().expect("identity before swap");

    let objects = repository.commondir().join(super::OBJECTS_DIRECTORY_NAME);
    let admitted = root.path().join("admitted-objects");
    std::fs::rename(&objects, &admitted).expect("move admitted object database");
    std::fs::create_dir(&objects).expect("replacement object database");
    index
        .add_frombuffer(&entry, OBJECT_SWAP_REPLACEMENT)
        .expect("write through pinned object database");

    let staged =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("replacement index entry");
    let oid = staged.id.to_string();
    let suffix = oid.split_at(OBJECT_ID_DIRECTORY_HEX_LENGTH);
    assert!(admitted.join(suffix.0).join(suffix.1).is_file());
    assert!(!objects.join(suffix.0).join(suffix.1).exists());
    assert_repository_metadata_changed(guard.verify(), "objects directory", &objects);
}

#[cfg(unix)]
#[test]
fn pinned_worktree_guard_refuses_directory_replacement() {
    run_pinned_directory_replacement(false);
}

#[cfg(unix)]
#[test]
fn pinned_admin_guard_refuses_directory_replacement() {
    run_pinned_directory_replacement(true);
}

#[cfg(unix)]
fn run_pinned_directory_replacement(replace_admin: bool) {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let guard = super::LinkedWorktreeWriteGuard::new(&repository).expect("pinned guard");
    let path = if replace_admin { repository.path() } else { checkout.as_path() };
    let displaced = root.path().join("displaced");
    guard.verify().expect("original directories");
    std::fs::rename(path, &displaced).expect("move pinned directory");
    std::fs::create_dir(path).expect("replace pinned directory");
    let role = if replace_admin { "Git directory" } else { "worktree" };
    assert_repository_metadata_changed(guard.verify(), role, path);
    assert_repository_metadata_changed(guard.attach_index(&repository), role, path);
}

#[cfg(unix)]
#[test]
fn bound_opens_reject_aliases_redirected_to_replacement_repository() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let replacement_path = root.path().join("replacement");
    let replacement = git2::Repository::init(&replacement_path).expect("replacement repository");
    let workdir_alias = root.path().join("workdir-alias");
    let gitdir_alias = root.path().join("gitdir-alias");
    std::os::unix::fs::symlink(&checkout, &workdir_alias).expect("workdir alias");
    std::os::unix::fs::symlink(original.path(), &gitdir_alias).expect("gitdir alias");

    with_repository_binding(&checkout, &admitted, || {
        let workdir = workdir_alias.to_str().expect("workdir path");
        assert_repository_metadata_changed(open_repository(workdir), "worktree", &workdir_alias);
        open_repository_worktree(&workdir_alias, OPERATION)?;
        open_repository_directory(&gitdir_alias, OPERATION)?;
        std::fs::remove_file(&workdir_alias).expect("remove workdir alias");
        std::fs::remove_file(&gitdir_alias).expect("remove gitdir alias");
        std::os::unix::fs::symlink(&replacement_path, &workdir_alias)
            .expect("redirect workdir alias");
        std::os::unix::fs::symlink(replacement.path(), &gitdir_alias)
            .expect("redirect gitdir alias");
        assert_repository_metadata_changed(open_repository(workdir), "worktree", &workdir_alias);
        assert_repository_metadata_changed(
            open_repository_worktree(&workdir_alias, OPERATION),
            "worktree",
            &workdir_alias,
        );
        assert_repository_metadata_changed(
            open_repository_directory(&gitdir_alias, OPERATION),
            "common directory",
            replacement.path(),
        );
        Ok(())
    })
    .expect("bound checks");
}

#[cfg(unix)]
#[test]
fn bound_open_rejects_checkout_redirected_to_sibling_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let opened_first = git2::Repository::open(&first).expect("first open");
    let admitted = repository_directories(&opened_first).expect("admitted metadata");
    let first_text = first.to_str().expect("first path");
    with_repository_binding(&first, &admitted, || {
        open_repository(first_text)?;
        std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
        std::os::unix::fs::symlink(&second, &first).expect("redirect first worktree");
        assert_repository_metadata_changed(open_repository(first_text), "worktree", &first);
        assert_repository_metadata_changed(
            subprocess_git_directory(&opened_first),
            "worktree",
            &first,
        );
        Ok(())
    })
    .expect("bound checks");
}

#[cfg(unix)]
#[test]
fn bound_checkout_open_rejects_git_pointer_redirected_to_sibling_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let admitted = repository_directories(&git2::Repository::open(&first).expect("first open"))
        .expect("admitted metadata");
    let second_pointer = std::fs::read(second.join(".git")).expect("second Git pointer");
    std::fs::write(first.join(".git"), second_pointer).expect("redirect first Git pointer");
    let redirected = git2::Repository::open(&first).expect("redirected repository opens");
    let redirected_metadata = repository_directories(&redirected).expect("redirected metadata");
    assert_eq!(redirected_metadata.common(), admitted.common());
    assert_ne!(redirected_metadata.gitdir(), admitted.gitdir());
    assert_eq!(
        redirected.workdir().expect("redirected workdir").canonicalize().expect("workdir path"),
        second.canonicalize().expect("second path")
    );

    with_repository_binding(&first, &admitted, || {
        assert_repository_metadata_changed(
            open_repository(first.to_str().expect("first path")),
            "worktree",
            &second,
        );
        assert_repository_metadata_changed(
            open_repository_worktree(&first, OPERATION),
            "Git directory",
            redirected_metadata.gitdir(),
        );
        assert_repository_metadata_changed(
            open_repository_directory(&first, OPERATION),
            "worktree",
            &second,
        );
        Ok(())
    })
    .expect("bound pointer checks");
}

#[cfg(unix)]
#[test]
fn binding_rejects_checkout_redirected_to_sibling_worktree_after_admission() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let admitted = repository_directories(&git2::Repository::open(&first).expect("first open"))
        .expect("admitted metadata");
    let sibling = repository_directories(&git2::Repository::open(&second).expect("second open"))
        .expect("sibling metadata");
    assert_eq!(admitted.common(), sibling.common());
    std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
    std::os::unix::fs::symlink(&second, &first).expect("redirect first worktree");

    let reached = std::cell::Cell::new(false);
    let result = with_repository_binding(&first, &admitted, || {
        reached.set(true);
        Ok(())
    });
    assert_repository_metadata_changed(result, "worktree", &first);
    assert!(!reached.get());
}

#[cfg(unix)]
#[test]
fn bound_open_accepts_checkout_through_symlinked_parent() {
    let root = tempfile::tempdir().expect("temporary directory");
    let parent = root.path().join("actual");
    std::fs::create_dir(&parent).expect("checkout parent");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&parent, &alias).expect("parent alias");
    let checkout = parent.join("checkout");
    git2::Repository::init(&checkout).expect("repository");
    let aliased_checkout = alias.join("checkout");
    let admitted = repository_directories(
        &git2::Repository::open(&aliased_checkout).expect("aliased repository"),
    )
    .expect("admitted metadata");
    let aliased_text = aliased_checkout.to_str().expect("aliased checkout path");
    let resolved_checkout = checkout.canonicalize().expect("resolved checkout path");
    let canonical_text = resolved_checkout.to_str().expect("canonical checkout path");

    with_repository_binding(&aliased_checkout, &admitted, || {
        let opened = open_repository(aliased_text)?;
        assert_ne!(opened.workdir(), Some(aliased_checkout.as_path()));
        assert_eq!(subprocess_git_directory(&opened)?, admitted.gitdir());
        open_repository(canonical_text)?;
        let replacement = git2::Repository::init(root.path().join("replacement"))
            .expect("replacement repository");
        let gitdir = checkout.join(".git");
        std::fs::rename(&gitdir, root.path().join("displaced-gitdir"))
            .expect("displace Git directory");
        std::os::unix::fs::symlink(replacement.path(), &gitdir).expect("redirect Git directory");
        assert_repository_metadata_changed(
            subprocess_git_directory(&opened),
            "Git directory",
            replacement.path(),
        );
        Ok(())
    })
    .expect("bound opens through symlinked parent");
}

#[cfg(unix)]
#[test]
fn bound_subprocess_reports_unavailable_after_checkout_disappears() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let admitted = repository_directories(&repository).expect("admitted metadata");

    with_repository_binding(&checkout, &admitted, || {
        std::fs::rename(&checkout, root.path().join("moved")).expect("move bound checkout");
        let error = subprocess_git_directory(&repository)
            .expect_err("missing checkout must be unavailable");
        assert!(matches!(
            error,
            Error::RepositoryPathUnavailable { path } if path == checkout
        ));
        Ok(())
    })
    .expect("bound disappearance check");
}

#[cfg(unix)]
#[test]
fn bound_open_rejects_sibling_worktree_replaced_at_same_checkout_path() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let opened_first = git2::Repository::open(&first).expect("first open");
    let admitted = repository_directories(&opened_first).expect("admitted metadata");
    let original_path = first.canonicalize().expect("original path");
    let original_directory = std::fs::metadata(&first).expect("original directory");

    with_repository_binding(&first, &admitted, || {
        std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
        std::fs::rename(&second, &first).expect("replace first with sibling worktree");
        std::os::unix::fs::symlink(&first, &second).expect("preserve sibling backpointer");
        assert_eq!(first.canonicalize().expect("replacement path"), original_path);
        let replacement_directory = std::fs::metadata(&first).expect("replacement directory");
        assert_ne!(
            (replacement_directory.dev(), replacement_directory.ino()),
            (original_directory.dev(), original_directory.ino())
        );
        git2::Repository::open(&first).expect("replacement repository can be opened");
        assert_repository_metadata_changed(
            open_repository_directory(&first, OPERATION),
            "worktree",
            &first,
        );
        Ok(())
    })
    .expect("bound replacement check");
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_head_size_reports_checked_file() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let admitted = repository_directories(&repository).expect("admitted metadata");
    let directory = std::fs::File::open(&checkout).expect("pinned checkout");
    let head = admitted.gitdir().join(super::PINNED_HEAD_FILE);
    std::fs::write(&head, vec![b'x'; super::MAX_PINNED_HEAD_BYTES + 1]).expect("oversized HEAD");

    let result = with_repository_binding(&checkout, &admitted, || {
        pinned_repository_config_after_pin(&directory, || Ok(()), |_| Ok(()))
    });
    assert_repository_metadata_changed(result, "HEAD file", &head);
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_config_keeps_admitted_git_directory_after_path_swap() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("admitted repository");
    original.remote("origin", PINNED_REMOTE_URL).expect("admitted remote");
    let config_path = original.path().join("config");
    let original_config = std::fs::read_to_string(&config_path).expect("repository config");
    std::fs::write(
        &config_path,
        format!("{original_config}\n[include]\n\tpath = {PINNED_INCLUDED_CONFIG}\n"),
    )
    .expect("include directive");
    std::fs::write(
        original.path().join(PINNED_INCLUDED_CONFIG),
        format!("[remote \"included\"]\n\turl = {PINNED_REMOTE_URL}\n"),
    )
    .expect("included config");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let directory = std::fs::File::open(&checkout).expect("pinned checkout");
    let parked_gitdir = root.path().join("admitted.git");

    let observed = with_repository_binding(&checkout, &admitted, || {
        pinned_repository_config_after_pin(
            &directory,
            || {
                std::fs::rename(checkout.join(".git"), &parked_gitdir)
                    .expect("move admitted Git directory");
                let replacement =
                    git2::Repository::init(&checkout).expect("replacement repository");
                replacement.remote("origin", REPLACEMENT_REMOTE_URL).expect("replacement remote");
                Ok(())
            },
            |config| {
                assert_eq!(
                    config.get_string(PINNED_INCLUDED_REMOTE_KEY).expect("included remote"),
                    PINNED_REMOTE_URL
                );
                std::fs::write(
                    parked_gitdir.join("config"),
                    format!(
                        "{original_config}\n[include]\n\tpath = {PINNED_INCLUDED_CONFIG}\n[remote \"refreshed\"]\n\turl = {REPLACEMENT_REMOTE_URL}\n"
                    ),
                )
                .expect("updated config");
                assert_eq!(
                    config.get_string(PINNED_REFRESHED_REMOTE_KEY).expect("refreshed remote"),
                    REPLACEMENT_REMOTE_URL
                );
                assert_eq!(
                    config.get_string(PINNED_INCLUDED_REMOTE_KEY).expect("included remote"),
                    PINNED_REMOTE_URL
                );
                Ok(config.get_string(PINNED_REMOTE_URL_KEY).expect("pinned remote URL"))
            },
        )
    })
    .expect("pinned configuration");
    assert_eq!(observed, PINNED_REMOTE_URL);
}

#[test]
fn core_symlinks_configuration_is_shared_across_operations() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let mut config = repository.config().expect("repository config");

    config.set_bool(CORE_SYMLINKS_KEY, true).expect("enable symlinks");
    assert!(
        core_symlinks_enabled(&repository, CONFLICT_CONFIG_OPERATION, CONFLICT_SYMLINK_OPERATION,)
            .expect("enabled symlinks")
    );
    assert!(
        core_symlinks_enabled(&repository, DIFF_CONFIG_OPERATION, DIFF_CONFIG_OPERATION)
            .expect("enabled symlinks for diff")
    );

    config.set_bool(CORE_SYMLINKS_KEY, false).expect("disable symlinks");
    assert!(
        !core_symlinks_enabled(&repository, CONFLICT_CONFIG_OPERATION, CONFLICT_SYMLINK_OPERATION,)
            .expect("disabled symlinks for conflict")
    );
    assert!(
        !core_symlinks_enabled(&repository, DIFF_CONFIG_OPERATION, DIFF_CONFIG_OPERATION)
            .expect("disabled symlinks")
    );

    config.remove(CORE_SYMLINKS_KEY).expect("remove symlink setting");
    let local_config =
        git2::Config::open(&repository.path().join("config")).expect("local repository config");
    assert!(matches!(
        local_config.get_entry(CORE_SYMLINKS_KEY),
        Err(error) if error.code() == git2::ErrorCode::NotFound
    ));
    assert!(
        core_symlinks_enabled_from_config(&local_config, DIFF_CONFIG_OPERATION)
            .expect("default symlink setting")
    );
    assert!(
        core_symlinks_enabled_from_config(&local_config, CONFLICT_SYMLINK_OPERATION)
            .expect("default symlink setting for conflict")
    );

    config.set_str(CORE_SYMLINKS_KEY, "invalid").expect("set malformed symlink setting");
    let conflict =
        core_symlinks_enabled(&repository, CONFLICT_CONFIG_OPERATION, CONFLICT_SYMLINK_OPERATION);
    let diff = core_symlinks_enabled(&repository, DIFF_CONFIG_OPERATION, DIFF_CONFIG_OPERATION);
    let conflict_detail = match conflict {
        Err(Error::Git { operation, detail }) => {
            assert_eq!(operation, CONFLICT_SYMLINK_OPERATION);
            detail
        }
        result => panic!("expected conflict symlink configuration error, got {result:?}"),
    };
    match diff {
        Err(Error::Git { operation, detail }) => {
            assert_eq!(operation, DIFF_CONFIG_OPERATION);
            assert_eq!(detail, conflict_detail);
        }
        result => panic!("expected diff symlink configuration error, got {result:?}"),
    }
}
