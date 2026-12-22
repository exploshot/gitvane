use std::{
    path::{Path, PathBuf},
    process,
};

#[cfg(unix)]
const GUEST_SETUP_STAGE_RACE_SUFFIX: &str = "1-1";

#[cfg(unix)]
#[test]
fn guest_setup_merge_rejects_entry_added_before_delete_walk() {
    let root = tempfile::tempdir().expect("stage parent");
    let stage = root.path().join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_RACE_SUFFIX
    ));
    std::fs::create_dir(&stage).expect("stage");
    std::fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"")
        .expect("building marker");
    let metadata = std::fs::metadata(&stage).expect("stage metadata");
    let unexpected = stage.join("unexpected");
    let error = git_engine::staged_directory_removal::remove_staged_directory_tree_no_follow_with(
        &stage,
        (metadata.dev(), metadata.ino()),
        |path| {
            if path == stage {
                std::fs::write(&unexpected, b"retained")?;
            }
            Ok(())
        },
    )
    .expect_err("late entry must stop removal");
    assert!(error.to_string().contains(&unexpected.display().to_string()));
    assert!(unexpected.is_file());
    assert!(stage.is_dir());
    let building = stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING);
    assert!(building.is_file());
    std::fs::remove_file(&unexpected).expect("remove early entry");
    let error = git_engine::staged_directory_removal::remove_staged_directory_tree_no_follow_with(
        &stage,
        (metadata.dev(), metadata.ino()),
        |path| {
            if path == building {
                std::fs::write(&unexpected, b"retained")?;
            }
            Ok(())
        },
    )
    .expect_err("late entry must retain the recovery marker");
    assert!(error.to_string().contains(&unexpected.display().to_string()));
    assert!(building.is_file());
    assert_eq!(std::fs::read(&unexpected).expect("late entry retained"), b"retained");
    std::fs::remove_file(&unexpected).expect("remove late entry");
    git_engine::staged_directory_removal::remove_staged_directory_tree_no_follow(
        &stage,
        (metadata.dev(), metadata.ino()),
    )
    .expect("retry stage removal");
    assert!(!stage.exists());
}

use git2::{Repository, WorktreeAddOptions};
use shared_errors::Error;
#[cfg(unix)]
use shared_types::WorktreeUnavailableReason;
use shared_types::{ConsequenceBlocker, WorktreeLockRequest, WorktreeRemoveWithBranchRequest};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use test_support::test_signature;

#[cfg(unix)]
const UNREADABLE_DIRECTORY_MODE: u32 = 0o000;

#[cfg(unix)]
struct RestorePermissions {
    path: PathBuf,
    permissions: std::fs::Permissions,
}

#[cfg(unix)]
impl RestorePermissions {
    fn deny(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let permissions =
            std::fs::metadata(&path).expect("directory metadata must load").permissions();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(UNREADABLE_DIRECTORY_MODE))
            .expect("directory permissions must change");
        Self { path, permissions }
    }
}

#[cfg(unix)]
impl Drop for RestorePermissions {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, self.permissions.clone());
    }
}

#[cfg(unix)]
struct RemoveDirectory(PathBuf);

#[cfg(unix)]
impl Drop for RemoveDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const EXPECTED_PRIMARY_WORKTREE_COUNT: usize = 1;
#[cfg(unix)]
const EXPECTED_WORKTREE_COUNT_WITHOUT_ADMIN: usize = 0;

const EXPECTED_WORKTREE_COUNT_AFTER_ADD: usize = 2;
const EXPECTED_PRUNED_WORKTREE_COUNT: usize = 1;
const FEATURE_BRANCH: &str = "feature";
const FEATURE_WORKTREE_NAME: &str = "feature-worktree";
const FEATURE_WORKTREE_PATH: &str = "feature-worktree";
const PRUNABLE_BRANCH: &str = "prunable";
const PRUNABLE_WORKTREE_NAME: &str = "prunable-worktree";
const PRUNABLE_WORKTREE_PATH: &str = "prunable-worktree";
const HEALTHY_BRANCH: &str = "healthy";
const HEALTHY_WORKTREE_NAME: &str = "healthy-worktree";
const HEALTHY_WORKTREE_PATH: &str = "healthy-worktree";
const EXPECTED_WORKTREE_COUNT_AFTER_TWO_ADDS: usize = 3;
const DIRTY_FILE: &str = "dirty.txt";
const SUBMODULE_DIRECTORY: &str = "module";
const SUBMODULE_FILE: &str = "module.txt";
const MODULES_DIRECTORY: &str = "modules";
const README_FILE: &str = "README.md";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const GITLINK_FILE: &str = ".git";
#[cfg(unix)]
const GITDIR_FILE: &str = "gitdir";
const CHECKOUT_STAGING_PREFIX: &str = "gitvane-worktree-removal-";
const ADMIN_STAGING_PREFIX: &str = "gitvane-worktree-admin-removal-";
const REMOVAL_RECOVERY_DIRECTORY: &str = "gitvane-worktree-removal-recovery";
#[cfg(unix)]
const VERIFIED_CHECKOUT_PREFIX: &str = "verified-checkout-";
#[cfg(unix)]
const LATE_FILE: &str = "notes.txt";
#[cfg(unix)]
const LATE_BYTES: &[u8] = b"written through an open folder";
const REMOVAL_STAGING_DIRECTORY: &str = "gitvane-worktree-removal-staging";
const STAGED_CHECKOUT_DIRECTORY: &str = "checkout";
const REMOVAL_PROVENANCE_FILE: &str = "provenance";
const REMOVAL_REPOSITORY_IDENTITY_FILE: &str = "repository-identity";
#[cfg(unix)]
const STAGED_DELETE_QUARANTINE_PREFIX: &str = "gitvane-staged-prune-";
#[cfg(unix)]
const QUARANTINE_STAGE_TOKEN_FILE: &str = "stage-token";
#[cfg(unix)]
const TEST_QUARANTINE_RECORD_FILE: &str = "quarantine-record";

#[cfg(unix)]
fn record_test_quarantine(
    root: &Path,
    path: &Path,
    identity: git_engine::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    use std::io::Write;

    let bytes = serde_json::to_vec(&serde_json::json!({
        "path": path,
        "staged": identity.staged,
        "quarantine": identity.quarantine,
        "stage_token": identity.stage_token,
        "sidecar": identity.sidecar,
        "holder": identity.holder.map(|holder| serde_json::json!({
            "path": holder.path,
            "identity": holder.identity,
        })),
    }))
    .map_err(std::io::Error::other)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(root.join(TEST_QUARANTINE_RECORD_FILE))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::File::open(root)?.sync_all()
}
const MACOS_FINDER_FILE: &str = ".DS_Store";
#[cfg(unix)]
const REMOVAL_RECORD_VERSION: u8 = 1;
#[cfg(unix)]
const CHECKOUT_LEASE_FILE: &str = "gitvane-checkout.lock";
#[cfg(unix)]
const WORKTREE_LEASE_OBSERVATION_DELAY: std::time::Duration = std::time::Duration::from_millis(200);
#[cfg(unix)]
const WORKTREE_LEASE_RELEASE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const STAGED_DELETE_FIXTURE_FILES: usize = 1000;
const CONCURRENT_STAGED_WRITES: usize = 32;
const DIFFERENT_WORKTREE_DIRECTORY: &str = "checkout-with-different-name";
#[cfg(unix)]
const ACTUAL_CHECKOUT_EXTENSION: &str = "actual";
const ESCAPE_LINK: &str = "escape-link";
const ESCAPE_TARGET: &str = "escape-target";
const DANGLING_LINK: &str = "dangling-link";
const DANGLING_TARGET: &str = "dangling-target";
const UNRESOLVABLE_ANCESTOR_FRAGMENT: &str = "ancestor cannot be canonicalized";
const EXPECTED_DIRTY_STATUS_ENTRY_COUNT: usize = 2;
const MINIMUM_LINKED_WORKTREE_POPULATION: usize = 1;

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

struct BareFixture {
    root: PathBuf,
    bare_path: PathBuf,
    linked_path: PathBuf,
    repo: Repository,
}

impl Drop for BareFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-worktrees-{name}-{}", process::id()));
    path
}

fn build_fixture(name: &str) -> Fixture {
    build_fixture_at(scratch_repo_path(name))
}

fn build_fixture_at(path: PathBuf) -> Fixture {
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");
    std::fs::write(path.join("README.md"), "fixture\n").expect("fixture file must be writable");

    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new("README.md")).expect("fixture file must be stageable");
    index.write().expect("index must be writable");

    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(Some("HEAD"), &signature, &signature, "initial commit", &tree, &[])
        .expect("initial commit must succeed");
    drop(tree);
    drop(index);

    let path = path.canonicalize().expect("fixture path must be canonicalizable");

    Fixture { path, repo }
}

fn build_bare_fixture(name: &str) -> BareFixture {
    let root = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("bare fixture root must be creatable");
    let bare_path = root.join("main.git");
    let linked_path = root.join(FEATURE_WORKTREE_PATH);
    let repo = Repository::init_bare(&bare_path).expect("bare repository must be initializable");
    let blob = repo.blob(b"fixture\n").expect("bare fixture blob must be writable");
    let mut builder = repo.treebuilder(None).expect("bare fixture tree must be creatable");
    builder.insert("README.md", blob, 0o100644).expect("bare fixture file must be insertable");
    let tree_oid = builder.write().expect("bare fixture tree must be writable");
    let tree = repo.find_tree(tree_oid).expect("bare fixture tree must be findable");
    let signature = test_signature();
    let commit_oid = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "initial commit", &tree, &[])
        .expect("bare fixture commit must succeed");
    repo.set_head("refs/heads/main").expect("bare fixture head must be set");
    let commit = repo.find_commit(commit_oid).expect("bare fixture commit must be findable");
    let branch =
        repo.branch(FEATURE_BRANCH, &commit, false).expect("bare fixture branch must be creatable");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree(FEATURE_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("bare fixture linked worktree must be creatable");
    drop(branch);
    drop(commit);
    drop(tree);
    drop(builder);
    let root = root.canonicalize().expect("bare fixture root must be canonicalizable");

    BareFixture {
        bare_path: root.join("main.git"),
        linked_path: root.join(FEATURE_WORKTREE_PATH),
        root,
        repo,
    }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn worktree_path(fixture: &Fixture, relative_path: &str) -> PathBuf {
    fixture.path.join(relative_path)
}

#[cfg(unix)]
fn create_directory_symlink(source: &Path, destination: &Path) {
    std::os::unix::fs::symlink(source, destination).expect("directory symlink must be creatable");
}

#[cfg(windows)]
fn create_directory_symlink(source: &Path, destination: &Path) {
    std::os::windows::fs::symlink_dir(source, destination)
        .expect("directory symlink must be creatable");
}

fn assert_population_and_count(actual: usize, expected: usize, minimum_population: usize) {
    assert!(
        actual >= minimum_population,
        "expected a runtime population of at least {minimum_population}, got {actual}"
    );
    assert_eq!(actual, expected, "unexpected worktree count");
}

#[test]
fn add_list_and_get_state_report_the_created_worktree() {
    let fixture = build_fixture("add-list-state");
    let state = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");

    assert_eq!(state.worktree.branch_name.as_deref(), Some(FEATURE_BRANCH));
    let expected_head_oid = fixture
        .repo
        .head()
        .expect("fixture head must be readable")
        .target()
        .expect("fixture head must have a target")
        .to_string();
    assert_eq!(state.worktree.head_oid.as_deref(), Some(expected_head_oid.as_str()));
    assert!(!state.worktree.is_current, "new worktree must not be current");
    assert!(!state.worktree.locked, "new worktree must not be locked");
    let added_path = state.worktree.path;

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let listed = worktrees
        .iter()
        .find(|worktree| worktree.path == added_path)
        .expect("created worktree must be listed");

    let selected = git_engine::get_worktree_state(repo_path(&fixture), &listed.path)
        .expect("worktree state must be available");
    assert_eq!(selected.worktree.branch_name.as_deref(), Some(FEATURE_BRANCH));
    assert!(!selected.worktree.is_current, "selected linked worktree must not be current");
}

#[test]
fn added_worktree_index_records_checked_out_file_stats() {
    let fixture = build_fixture("add-index-stats");
    let state = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let linked = git2::Repository::open(&state.worktree.path).expect("linked worktree must open");
    let tree = linked.head().expect("head").peel_to_tree().expect("head tree");
    let mut tracked = 0_usize;
    tree.walk(git2::TreeWalkMode::PreOrder, |_, entry| {
        if entry.kind() == Some(git2::ObjectType::Blob) {
            tracked += 1;
        }
        git2::TreeWalkResult::Ok
    })
    .expect("head tree must walk");
    assert!(tracked > 0, "fixture must track files");
    let index = linked.index().expect("linked index");
    assert_eq!(index.len(), tracked);
    let workdir = linked.workdir().expect("linked workdir");
    for entry in index.iter() {
        let relative = std::str::from_utf8(&entry.path).expect("index path must be UTF-8");
        let metadata =
            std::fs::symlink_metadata(workdir.join(relative)).expect("file must be checked out");
        assert_eq!(u64::from(entry.file_size), metadata.len(), "{relative} size not recorded");
        assert_eq!(
            i64::from(entry.mtime.seconds()),
            metadata.mtime(),
            "{relative} mtime not recorded"
        );
    }
}

#[test]
fn listing_marks_only_the_opened_worktree_as_current() {
    let fixture = build_fixture("current-flag");
    let linked = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created")
    .worktree
    .path;
    let main = repo_path(&fixture).to_owned();

    let from_main = git_engine::list_worktrees(&main).expect("main listing");
    assert_population_and_count(from_main.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, 2);
    let current_from_main: Vec<_> = from_main
        .iter()
        .filter(|worktree| worktree.is_current)
        .map(|worktree| &worktree.path)
        .collect();
    assert_eq!(current_from_main, vec![&main]);

    let from_linked = git_engine::list_worktrees(&linked).expect("linked listing");
    assert_population_and_count(from_linked.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, 2);
    let current_from_linked: Vec<_> = from_linked
        .iter()
        .filter(|worktree| worktree.is_current)
        .map(|worktree| &worktree.path)
        .collect();
    assert_eq!(current_from_linked, vec![&linked]);
}

#[cfg(unix)]
#[test]
fn unreadable_linked_checkout_and_admin_remain_listed_with_typed_state() {
    let fixture = build_fixture("unreadable-linked-worktree");
    let checkout_path = scratch_repo_path("unreadable-linked-checkout");
    let _ = std::fs::remove_dir_all(&checkout_path);
    let _checkout_cleanup = RemoveDirectory(checkout_path.clone());
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        checkout_path.to_str().expect("checkout path must be UTF-8"),
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("linked worktree must be created");
    let directories = [
        PathBuf::from(&added.worktree.path),
        fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME),
    ];
    for directory in directories {
        let expected_path = if directory.as_path() == Path::new(&added.worktree.path) {
            added.worktree.path.clone()
        } else {
            directory.to_str().expect("admin path must be UTF-8").to_string()
        };
        let _restore = RestorePermissions::deny(directory);
        let worktrees =
            git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
        assert_population_and_count(
            worktrees.len(),
            EXPECTED_WORKTREE_COUNT_AFTER_ADD,
            EXPECTED_PRIMARY_WORKTREE_COUNT,
        );
        let linked = worktrees
            .iter()
            .find(|worktree| worktree.path == expected_path)
            .expect("linked worktree must remain listed");
        assert_eq!(linked.unavailable_reason, Some(WorktreeUnavailableReason::PermissionDenied));
        let paths: Vec<String> = worktrees.iter().map(|worktree| worktree.path.clone()).collect();
        let states = git_engine::get_worktree_states_with_hook(
            repo_path(&fixture),
            &paths,
            |_| Ok(()),
            &git_engine::get_repository_status_with_checkpoint,
            &|| Ok(()),
        )
        .expect("worktree states must load");
        assert_population_and_count(
            states.len(),
            EXPECTED_WORKTREE_COUNT_AFTER_ADD,
            EXPECTED_PRIMARY_WORKTREE_COUNT,
        );
        let linked_state = states
            .iter()
            .find(|state| state.path == expected_path)
            .expect("linked state must remain listed");
        assert!(linked_state.error.is_none());
        let linked_state = linked_state.state.as_ref().expect("linked state must exist");
        assert_eq!(
            linked_state.worktree.unavailable_reason,
            Some(WorktreeUnavailableReason::PermissionDenied)
        );
        assert!(linked_state.status.entries.is_empty());
        let main_state = states
            .iter()
            .find(|state| state.path == repo_path(&fixture))
            .expect("main state must remain listed");
        assert!(main_state.error.is_none());
        assert!(main_state.state.is_some());
        let single = git_engine::get_worktree_state(repo_path(&fixture), &expected_path)
            .expect("unreadable linked worktree must have a typed state");
        assert_eq!(
            single.worktree.unavailable_reason,
            Some(WorktreeUnavailableReason::PermissionDenied)
        );
    }
}

#[test]
fn remove_worktree_uses_registration_name_when_checkout_directory_has_a_different_name() {
    let fixture = build_fixture("remove-different-directory-name");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        DIFFERENT_WORKTREE_DIRECTORY,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = worktree_path(&fixture, DIFFERENT_WORKTREE_DIRECTORY);
    let common = fixture.repo.commondir().canonicalize().expect("common Git directory");
    let admin = common.join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    assert!(checkout.is_dir());
    assert!(admin.is_dir());

    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("worktree with a different directory name must be removed");
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(!checkout.exists());
    assert!(!admin.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
}

#[test]
fn remove_worktree_with_missing_checkout_removes_only_registration() {
    let fixture = build_fixture("remove-missing-checkout");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    std::fs::remove_dir_all(checkout).expect("checkout must be removable");
    assert!(admin.is_dir());

    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("missing checkout registration must be removable");
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(removed.worktree.prunable);
    assert!(removed.status.entries.is_empty());
    assert!(!checkout.exists());
    assert!(!admin.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        listed.len(),
        EXPECTED_PRIMARY_WORKTREE_COUNT,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
}

#[test]
fn remove_worktree_clears_checkout_registration_and_staging_directories() {
    let fixture = build_fixture("remove-complete");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    assert!(checkout.exists());
    assert!(admin.exists());
    assert_eq!(fixture.repo.worktrees().expect("worktree names must list").len(), 1);

    git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("worktree must be removed");

    assert!(!checkout.exists());
    assert!(!admin.exists());
    assert!(!fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY).exists());
    assert_eq!(fixture.repo.worktrees().expect("worktree names must list").len(), 0);
    let checkout_entries = std::fs::read_dir(&fixture.path)
        .expect("checkout parent must be readable")
        .collect::<Result<Vec<_>, _>>()
        .expect("checkout parent entries must be readable");
    assert!(!checkout_entries.is_empty());
    assert!(!checkout_entries.iter().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with(CHECKOUT_STAGING_PREFIX) && name != REMOVAL_STAGING_DIRECTORY
    }));
    let admin_entries = std::fs::read_dir(fixture.repo.commondir())
        .expect("common git directory must be readable")
        .collect::<Result<Vec<_>, _>>()
        .expect("common git directory entries must be readable");
    assert!(!admin_entries.is_empty());
    assert!(!admin_entries.iter().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with(ADMIN_STAGING_PREFIX) || name.starts_with(CHECKOUT_STAGING_PREFIX)
    }));
}

#[test]
fn prune_preserves_unowned_staging_beside_the_main_checkout() {
    let parent = tempfile::tempdir().expect("isolated checkout parent");
    let fixture = build_fixture_at(parent.path().join("repository"));
    let linked_path = parent.path().join(FEATURE_WORKTREE_PATH);
    let linked = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        linked_path.to_str().expect("linked checkout path"),
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("linked worktree beside main checkout");
    assert_eq!(Path::new(&linked.worktree.path).parent(), fixture.path.parent());
    let unrelated_root = parent.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&unrelated_root).expect("unrelated root");
    let finder_file = unrelated_root.join(MACOS_FINDER_FILE);
    std::fs::write(&finder_file, b"finder").expect("unrelated metadata");
    let sibling = parent.path().join(format!("{CHECKOUT_STAGING_PREFIX}unowned"));
    std::fs::create_dir(&sibling).expect("unowned sibling");
    let ambient_entries = std::fs::read_dir(parent.path()).expect("checkout parent").count();
    assert!(ambient_entries >= 4);

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert_eq!(std::fs::read(&finder_file).expect("unrelated metadata preserved"), b"finder");
    assert!(sibling.is_dir());
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(result.staged_path_outcomes.is_empty());

    std::fs::remove_file(&finder_file).expect("remove unrelated metadata");
    let empty_result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune empty root");

    assert!(unrelated_root.is_dir());
    assert!(sibling.is_dir());
    assert!(empty_result.unrecovered_staged_paths.is_empty());
    assert!(empty_result.staged_path_outcomes.is_empty());
}

#[test]
fn remove_staged_directory_retries_after_injected_directory_not_empty_with_concurrent_writer() {
    let fixture = build_fixture("remove-staged-retry");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}retry"));
    std::fs::create_dir(&staged).unwrap();
    for index in 0..STAGED_DELETE_FIXTURE_FILES {
        std::fs::write(staged.join(format!("file-{index}")), b"fixture").unwrap();
    }
    assert!(std::fs::read_dir(&staged).unwrap().count() > 1);
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn({
        let staged = staged.clone();
        move || {
            for index in 0..CONCURRENT_STAGED_WRITES {
                if std::fs::write(staged.join(format!("finder-{index}.DS_Store")), b"finder")
                    .is_ok()
                    && index == 0
                {
                    started_tx.send(()).unwrap();
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    });
    started_rx.recv().unwrap();
    let mut attempts = 0;
    git_engine::staged_directory_removal::remove_staged_directory_with(&staged, |path| {
        attempts += 1;
        if attempts == 1 {
            Err(std::io::Error::from(std::io::ErrorKind::DirectoryNotEmpty))
        } else {
            std::fs::remove_dir_all(path)
        }
    })
    .unwrap();
    writer.join().unwrap();

    assert!(attempts > 1);
    assert!(!staged.exists());
}

#[cfg(unix)]
#[test]
fn prune_staging_preserves_replacement_inserted_during_directory_removal() {
    let fixture = build_fixture("prune-staging-final-swap");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}final-swap"));
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(
        staged.join(REMOVAL_PROVENANCE_FILE),
        staged.file_name().unwrap().as_encoded_bytes(),
    )
    .unwrap();

    let recovered =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_with(
            &staged,
            Some(REMOVAL_PROVENANCE_FILE),
            MACOS_FINDER_FILE,
            |path, identity| record_test_quarantine(&fixture.path, path, identity),
            |directory, name| {
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())
                    .map_err(std::io::Error::from)
            },
            |parent, name| {
                std::fs::create_dir(&staged)?;
                rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                    .map_err(std::io::Error::from)
            },
        )
        .unwrap();

    assert!(recovered);
    assert!(staged.is_dir());
}

#[cfg(unix)]
#[test]
fn prune_recorded_staging_refuses_same_name_directory_replacement() {
    use std::os::unix::fs::MetadataExt;

    let fixture = build_fixture("prune-recorded-staging-replacement");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}recorded"));
    let displaced = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}displaced"));
    std::fs::create_dir(&staged).unwrap();
    let validated = std::fs::symlink_metadata(&staged).unwrap();
    std::fs::rename(&staged, &displaced).unwrap();
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"replacement").unwrap();

    let recovered = git_engine::staged_directory_removal::remove_staged_directory_without_checkout(
        &staged,
        None,
        MACOS_FINDER_FILE,
        (validated.dev(), validated.ino()),
    )
    .unwrap();

    assert!(!recovered);
    assert_eq!(std::fs::read(staged.join(MACOS_FINDER_FILE)).unwrap(), b"replacement");
    assert!(displaced.is_dir());
}

#[cfg(unix)]
#[test]
fn prune_recorded_staging_does_not_delete_symlink_replacement_target() {
    let fixture = build_fixture("prune-recorded-staging-symlink-swap");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}recorded"));
    let moved = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}moved"));
    let victim = fixture.path.join("victim");
    std::fs::create_dir(&staged).unwrap();
    std::fs::create_dir(&victim).unwrap();
    for directory in [&staged, &victim] {
        std::fs::write(directory.join(MACOS_FINDER_FILE), b"finder").unwrap();
    }

    let mut swapped = false;
    let recovered =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_with(
            &staged,
            None,
            MACOS_FINDER_FILE,
            |path, identity| record_test_quarantine(&fixture.path, path, identity),
            |directory, name| {
                if !swapped {
                    std::fs::rename(&staged, &moved)?;
                    std::os::unix::fs::symlink(&victim, &staged)?;
                    swapped = true;
                }
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())
                    .map_err(std::io::Error::from)
            },
            |parent, name| {
                rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                    .map_err(std::io::Error::from)
            },
        )
        .unwrap();

    assert!(swapped);
    assert!(!recovered);
    assert!(std::fs::symlink_metadata(&staged).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(victim.join(MACOS_FINDER_FILE)).unwrap(), b"finder");
    assert!(!moved.join(MACOS_FINDER_FILE).exists());
}

#[cfg(unix)]
#[test]
fn remove_worktree_waits_for_repository_lease() {
    let fixture = build_fixture("remove-waits-for-lease");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fixture.repo.commondir().join(CHECKOUT_LEASE_FILE))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let repo_path = repo_path(&fixture).to_string();
    let checkout = added.worktree.path;
    let worker_checkout = checkout.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        result_tx.send(git_engine::remove_worktree(&repo_path, &worker_checkout, 0)).unwrap();
    });
    started_rx.recv().unwrap();

    assert!(matches!(
        result_rx.recv_timeout(WORKTREE_LEASE_OBSERVATION_DELAY),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    drop(lock);
    result_rx.recv_timeout(WORKTREE_LEASE_RELEASE_TIMEOUT).unwrap().unwrap();
    worker.join().unwrap();

    assert!(!Path::new(&checkout).exists());
}

#[cfg(unix)]
fn removal_identity(path: &Path) -> serde_json::Value {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path).expect("recorded directory must exist");
    serde_json::json!({"device": metadata.dev(), "inode": metadata.ino()})
}

#[cfg(unix)]
struct RecordedRemoval {
    checkout: PathBuf,
    staging: PathBuf,
    admin: PathBuf,
    staged_admin: PathBuf,
    marker: PathBuf,
}

#[cfg(unix)]
fn recorded_removal(fixture: &Fixture) -> RecordedRemoval {
    recorded_removal_at(fixture, FEATURE_WORKTREE_PATH)
}

#[cfg(unix)]
fn recorded_removal_at(fixture: &Fixture, checkout_path: &str) -> RecordedRemoval {
    let placement = if Path::new(checkout_path).is_absolute() {
        git_engine::WorktreePlacement::OutsideRepository
    } else {
        git_engine::WorktreePlacement::ContainedInRepository
    };
    let added = git_engine::add_worktree_with_placement(
        repo_path(fixture),
        FEATURE_WORKTREE_NAME,
        checkout_path,
        FEATURE_BRANCH,
        placement,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("linked worktree must be created");
    let checkout = PathBuf::from(added.worktree.path);
    let common = fixture.repo.commondir().canonicalize().expect("common Git directory");
    let admin = common.join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).expect("staging root must be created");
    let staging = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .expect("staging must be created")
        .keep();
    let admin_temp = tempfile::Builder::new()
        .prefix(ADMIN_STAGING_PREFIX)
        .tempdir_in(&common)
        .expect("admin staging name must be reserved");
    let staged_admin = admin_temp.path().to_path_buf();
    admin_temp.close().expect("admin staging reservation must close");
    let recovery = common.join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir_all(&recovery).expect("recovery directory must be created");
    let marker = recovery.join(staging.file_name().unwrap());
    let record = serde_json::json!({
        "version": REMOVAL_RECORD_VERSION,
        "checkout": checkout,
        "staging": staging,
        "admin": admin,
        "staged_admin": staged_admin,
        "checkout_identity": removal_identity(&checkout),
        "staging_identity": removal_identity(&staging),
        "admin_identity": removal_identity(&admin),
    });
    std::fs::write(&marker, serde_json::to_vec(&record).unwrap()).expect("record must be written");
    RecordedRemoval { checkout, staging, admin, staged_admin, marker }
}

#[cfg(unix)]
#[test]
fn prune_finishes_removal_setup_crashes_before_and_during_provenance_publication() {
    let crash_points = ["before-stage", "empty-stage", "partial-provenance", "full-provenance"];
    for crash_point in crash_points {
        let fixture = build_fixture(&format!("removal-setup-{crash_point}"));
        let mut removal = recorded_removal(&fixture);
        let legacy_root = removal.staging.parent().expect("legacy staging root");
        let sibling = removal
            .checkout
            .parent()
            .expect("checkout parent")
            .join(removal.staging.file_name().expect("stage token"));
        std::fs::rename(&removal.staging, &sibling).expect("stage moved beside checkout");
        std::fs::remove_dir(legacy_root).expect("legacy staging root removed");
        removal.staging = sibling;
        let common = fixture.repo.commondir().canonicalize().expect("common Git directory");
        let token =
            removal.staging.file_name().expect("stage token").to_str().expect("UTF-8 token");
        let setup = serde_json::json!({
            "repository_identity": common,
            "original_checkout": removal.checkout,
            "admin": removal.admin,
            "staging_directory": removal.staging,
            "token": token,
            "setup_pending": true,
        });
        std::fs::write(&removal.marker, serde_json::to_vec(&setup).expect("setup bytes"))
            .expect("setup marker");
        if crash_point == "before-stage" {
            std::fs::remove_dir(&removal.staging).expect("empty stage removed");
        }
        if crash_point == "partial-provenance" {
            std::fs::write(removal.staging.join(REMOVAL_PROVENANCE_FILE), b"partial")
                .expect("partial provenance");
            std::fs::write(removal.staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE), b"partial")
                .expect("partial identity");
        }
        if crash_point == "full-provenance" {
            std::fs::write(removal.staging.join(REMOVAL_PROVENANCE_FILE), token)
                .expect("provenance");
            std::fs::write(
                removal.staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE),
                common.as_os_str().as_encoded_bytes(),
            )
            .expect("repository identity");
        }
        if crash_point == "partial-provenance" {
            let temporary = tempfile::NamedTempFile::new_in(
                removal.marker.parent().expect("recovery directory"),
            )
            .expect("temporary record");
            std::fs::write(temporary.path(), b"{").expect("truncated temporary record");
            temporary.keep().expect("temporary record retained after crash");
        }

        let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("setup replay");

        assert!(!result.recovered_staged_paths.is_empty());
        assert!(
            result.unrecovered_staged_paths.is_empty(),
            "{crash_point}: {:?}",
            result.unrecovered_staged_paths
        );
        assert!(
            result.recovered_staged_paths.contains(&removal.staging.to_string_lossy().into_owned())
        );
        assert!(!removal.marker.exists());
        assert!(!removal.staging.exists());
        assert!(removal.checkout.is_dir());
        assert!(removal.admin.is_dir());
    }
}

#[cfg(unix)]
#[test]
fn prune_recovers_snapshot_quarantine_across_record_and_rename_crashes() {
    #[derive(Clone, Copy, Debug)]
    enum CrashPoint {
        AfterRecord,
        AfterRename,
    }
    let crash_points = [CrashPoint::AfterRecord, CrashPoint::AfterRename];
    assert_eq!(crash_points.len(), 2);
    for crash_point in crash_points {
        let fixture = build_fixture(&format!("snapshot-quarantine-{crash_point:?}"));
        let removal = recorded_removal(&fixture);
        let extra = removal.staging.join("extra");
        std::fs::create_dir(&extra).unwrap();
        std::fs::write(extra.join("file"), b"remove").unwrap();
        let parent = removal.staging.parent().unwrap();
        let parent_metadata = std::fs::metadata(parent).unwrap();
        let stage_metadata = std::fs::metadata(&removal.staging).unwrap();
        let parent_identity = (parent_metadata.dev(), parent_metadata.ino());
        let stage_identity = (stage_metadata.dev(), stage_metadata.ino());
        let entries = git_engine::staged_directory_removal::record_staged_checkout_snapshot(
            parent,
            removal.staging.file_name().unwrap().to_str().unwrap(),
            parent_identity,
            stage_identity,
        )
        .unwrap();
        let mut quarantine_path = None;
        let interrupted =
            git_engine::staged_directory_removal::remove_snapshot_directory_bound_all_recorded_with(
                &removal.staging,
                &entries,
                parent_identity,
                stage_identity,
                None,
                |quarantine, identity| {
                    let mut record: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&removal.marker)?)
                            .map_err(std::io::Error::other)?;
                    record["quarantine"] = serde_json::json!({
                        "path": quarantine,
                        "staging_device": identity.staged.0,
                        "staging_inode": identity.staged.1,
                        "quarantine_device": identity.quarantine.0,
                        "quarantine_inode": identity.quarantine.1,
                        "snapshot_tree": true,
                    });
                    std::fs::write(
                        &removal.marker,
                        serde_json::to_vec(&record).map_err(std::io::Error::other)?,
                    )?;
                    std::fs::File::open(&removal.marker)?.sync_all()?;
                    std::fs::File::open(removal.marker.parent().unwrap())?.sync_all()?;
                    quarantine_path = Some(quarantine.to_path_buf());
                    Ok(())
                },
                |phase, path| match (crash_point, phase) {
                    (
                        CrashPoint::AfterRecord,
                        git_engine::staged_directory_removal::SnapshotRemovalPhase::Recorded,
                    ) => Err(std::io::ErrorKind::Interrupted.into()),
                    (
                        CrashPoint::AfterRename,
                        git_engine::staged_directory_removal::SnapshotRemovalPhase::RootMoved,
                    ) => {
                        assert!(path.is_dir());
                        Err(std::io::ErrorKind::Interrupted.into())
                    }
                    _ => Ok(()),
                },
            );
        assert!(interrupted.is_err());
        let quarantine = quarantine_path.unwrap();
        assert!(quarantine.is_dir());
        match crash_point {
            CrashPoint::AfterRecord => assert!(removal.staging.is_dir()),
            CrashPoint::AfterRename => assert!(!removal.staging.exists()),
        }

        let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

        assert_eq!(
            result.recovered_staged_paths,
            vec![removal.staging.to_str().unwrap().to_owned()]
        );
        assert!(result.unrecovered_staged_paths.is_empty());
        assert!(!removal.marker.exists());
        assert!(!removal.staging.exists());
        assert!(!quarantine.exists());
        assert!(removal.checkout.is_dir());
    }
}

#[cfg(unix)]
#[test]
fn prune_reports_symlinked_staging_root_without_following_it() {
    let fixture = build_fixture("recorded-removal-symlinked-root");
    let removal = recorded_removal(&fixture);
    let unrelated = removal.staging.join("unrelated");
    std::fs::create_dir(&unrelated).expect("unrelated directory must be created");
    std::fs::write(unrelated.join("keep"), b"unrelated").expect("unrelated file must be written");
    let staging_root = removal.staging.parent().unwrap();
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let moved = outside.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::rename(staging_root, &moved).expect("staging root must be moved");
    std::os::unix::fs::symlink(&moved, staging_root).expect("staging root symlink must be created");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert!(result.recovered_staged_paths.is_empty());
    assert!(result.unrecovered_staged_paths.contains(&removal.marker.to_str().unwrap().to_owned()));
    assert!(result.unrecovered_staged_paths.contains(&staging_root.to_str().unwrap().to_owned()));
    assert!(unrelated.join("keep").exists());
    assert!(removal.marker.exists());
    assert!(removal.checkout.exists());
}

#[cfg(unix)]
#[test]
fn prune_reports_unreadable_record_and_continues_recovery() {
    let fixture = build_fixture("recorded-removal-unreadable");
    let removal = recorded_removal(&fixture);
    let unreadable = removal.marker.parent().unwrap().join(format!("{CHECKOUT_STAGING_PREFIX}aaa"));
    std::fs::write(&unreadable, b"unreadable").expect("record must be written");
    let _restore = RestorePermissions::deny(unreadable.clone());
    assert!(std::fs::File::open(&unreadable).is_err());
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert_eq!(result.recovered_staged_paths, vec![removal.staging.to_str().unwrap().to_owned()]);
    assert!(result.unrecovered_staged_paths.contains(&unreadable.to_str().unwrap().to_owned()));
    assert!(unreadable.exists());
    assert!(!removal.marker.exists());
}

#[cfg(unix)]
#[test]
fn prune_recovers_record_and_reports_sibling_staging_outside_remaining_worktree_parents() {
    let fixture = build_fixture("recorded-removal-outside-parent");
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    std::fs::rename(&removal.admin, &removal.staged_admin).expect("admin must be staged");
    assert_eq!(
        fixture.repo.worktrees().expect("worktree names must load").len(),
        EXPECTED_WORKTREE_COUNT_WITHOUT_ADMIN
    );
    let sibling_file = outside.path().join(format!("{CHECKOUT_STAGING_PREFIX}sibling-file"));
    let sibling_link = outside.path().join(format!("{CHECKOUT_STAGING_PREFIX}sibling-link"));
    std::fs::write(&sibling_file, b"unrelated").expect("sibling file must be written");
    std::os::unix::fs::symlink(&sibling_file, &sibling_link).expect("sibling link must be created");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert_eq!(result.recovered_staged_paths, vec![removal.staging.to_str().unwrap().to_owned()]);
    assert_eq!(
        result.unrecovered_staged_paths,
        vec![sibling_file.to_str().unwrap().to_owned(), sibling_link.to_str().unwrap().to_owned()]
    );
    assert!(!removal.marker.exists());
    assert!(!staged.exists());
    assert!(!removal.staged_admin.exists());
}

#[cfg(unix)]
#[test]
fn prune_preserves_modules_added_to_staged_admin() {
    let fixture = build_fixture("recorded-removal-modules-added-after-staging");
    let removal = recorded_removal(&fixture);
    let staged_checkout = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged_checkout).unwrap();
    std::fs::rename(&removal.admin, &removal.staged_admin).unwrap();
    let module = removal.staged_admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE);
    std::fs::create_dir(module.parent().unwrap()).unwrap();
    std::fs::write(&module, b"retained module object").unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(!result.unrecovered_staged_paths.is_empty());
    assert!(result.unrecovered_staged_paths.contains(&removal.marker.to_str().unwrap().to_owned()));
    assert_eq!(std::fs::read(&module).unwrap(), b"retained module object");
    assert!(removal.staged_admin.is_dir());
    assert!(staged_checkout.is_dir());
    assert!(removal.marker.is_file());
}

#[cfg(unix)]
#[test]
fn prune_replays_recorded_removal_across_checkout_admin_and_partial_deletion_crashes() {
    #[derive(Clone, Copy, Debug)]
    enum CrashPoint {
        BeforeCheckoutRename,
        AfterCheckoutRename,
        AfterAdminRename,
        DuringDeletion,
        AfterCheckoutDeletion,
    }
    let crash_points = [
        CrashPoint::BeforeCheckoutRename,
        CrashPoint::AfterCheckoutRename,
        CrashPoint::AfterAdminRename,
        CrashPoint::DuringDeletion,
        CrashPoint::AfterCheckoutDeletion,
    ];
    assert_eq!(crash_points.len(), 5);
    for crash_point in crash_points {
        let fixture = build_fixture(&format!("recorded-removal-{crash_point:?}"));
        let removal = recorded_removal(&fixture);
        if !matches!(crash_point, CrashPoint::BeforeCheckoutRename) {
            std::fs::rename(&removal.checkout, removal.staging.join(STAGED_CHECKOUT_DIRECTORY))
                .expect("checkout must be staged");
        }
        if matches!(
            crash_point,
            CrashPoint::AfterAdminRename
                | CrashPoint::DuringDeletion
                | CrashPoint::AfterCheckoutDeletion
        ) {
            std::fs::rename(&removal.admin, &removal.staged_admin).expect("admin must be staged");
        }
        if matches!(crash_point, CrashPoint::DuringDeletion) {
            std::fs::remove_file(
                removal.staging.join(STAGED_CHECKOUT_DIRECTORY).join(GITLINK_FILE),
            )
            .expect("partial checkout deletion must be simulated");
            std::fs::remove_file(removal.staged_admin.join(GITDIR_FILE))
                .expect("partial admin deletion must be simulated");
        }
        if matches!(crash_point, CrashPoint::AfterCheckoutDeletion) {
            std::fs::remove_dir_all(removal.staging.join(STAGED_CHECKOUT_DIRECTORY))
                .expect("staged checkout must be deleted");
            std::fs::remove_dir(&removal.staging).expect("staging must be deleted");
        }

        let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");
        assert!(result.unrecovered_staged_paths.is_empty());
        assert!(!removal.marker.exists());
        assert!(!removal.staging.exists());
        if matches!(crash_point, CrashPoint::BeforeCheckoutRename) {
            assert_eq!(
                result.recovered_staged_paths,
                vec![removal.staging.to_str().unwrap().to_owned()]
            );
            assert!(removal.checkout.exists());
            assert!(removal.admin.exists());
        } else {
            assert_eq!(
                result.recovered_staged_paths,
                vec![removal.staging.to_str().unwrap().to_owned()]
            );
            assert!(!removal.checkout.exists());
            assert!(!removal.admin.exists());
            assert!(!removal.staged_admin.exists());
        }
    }
}

#[cfg(unix)]
#[test]
fn staged_removal_frees_the_repository_before_its_files_and_prune_finishes_an_interrupted_one() {
    for (interrupted, branch_cleanup) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let fixture = build_fixture(&format!("staged-removal-{interrupted}-{branch_cleanup}"));
        let added = git_engine::add_worktree(
            repo_path(&fixture),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_PATH,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("worktree must be created");
        let checkout = PathBuf::from(&added.worktree.path);
        let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
        let mut staged = None;
        if branch_cleanup {
            let candidate =
                git_engine::validate_merge_cleanup_branch(repo_path(&fixture), FEATURE_BRANCH)
                    .expect("cleanup candidate");
            let cleaned = git_engine::stage_branch_cleanup(
                repo_path(&fixture),
                &candidate,
                &git_engine::BranchCleanupCondition::Head,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &mut staged,
            )
            .expect("branch cleanup must be staged");
            assert!(cleaned.branch_deleted);
        } else {
            git_engine::stage_worktree_removal(
                repo_path(&fixture),
                &added.worktree.path,
                0,
                &mut staged,
            )
            .expect("removal must be staged");
        }
        let staged = staged.expect("files must still wait for deletion");
        assert!(!checkout.exists());
        let records: Vec<_> = std::fs::read_dir(&recovery)
            .expect("recovery directory")
            .map(|entry| entry.expect("record").file_name())
            .filter(|name| !name.to_string_lossy().starts_with(VERIFIED_CHECKOUT_PREFIX))
            .collect();
        assert_eq!(records.len(), 1);
        let staging = fixture.repo.commondir().join(&records[0]);
        let waiting = staging.join(STAGED_CHECKOUT_DIRECTORY).join(README_FILE);
        assert!(waiting.is_file());

        git_engine::add_worktree(
            repo_path(&fixture),
            HEALTHY_WORKTREE_NAME,
            HEALTHY_WORKTREE_PATH,
            HEALTHY_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("the repository must accept changes while files wait for deletion");
        git_engine::add_worktree(
            repo_path(&fixture),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_PATH,
            PRUNABLE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("the removed path must be free again");
        let during = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must run");
        assert!(during.recovered_staged_paths.is_empty());
        assert!(during.unrecovered_staged_paths.is_empty());
        assert!(waiting.is_file());

        if interrupted {
            drop(staged);
            let recovered =
                git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");
            assert_eq!(recovered.recovered_staged_paths.len(), 1);
            assert!(recovered.unrecovered_staged_paths.is_empty());
        } else {
            staged.delete().expect("files must be deleted");
        }
        assert!(!staging.exists());
        assert!(!recovery.exists());
        assert!(checkout.join(README_FILE).is_file());
        assert_eq!(fixture.repo.worktrees().expect("worktrees").len(), 2);
    }
}

#[cfg(unix)]
#[test]
fn branch_cleanup_keeps_a_file_that_was_written_after_the_checkout_was_verified() {
    for (interrupted, late_file) in
        [(false, LATE_FILE), (true, LATE_FILE), (false, README_FILE), (true, README_FILE)]
    {
        let fixture = build_fixture(&format!("late-write-{interrupted}-{late_file}"));
        let added = git_engine::add_worktree(
            repo_path(&fixture),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_PATH,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("worktree must be added");
        let open_folder =
            std::fs::File::open(&added.worktree.path).expect("folder opened before the cleanup");
        let candidate =
            git_engine::validate_merge_cleanup_branch(repo_path(&fixture), FEATURE_BRANCH)
                .expect("cleanup candidate");
        let mut staged = None;
        git_engine::stage_branch_cleanup(
            repo_path(&fixture),
            &candidate,
            &git_engine::BranchCleanupCondition::Head,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            &mut staged,
        )
        .expect("branch cleanup must be staged");
        let staged = staged.expect("files must still wait for deletion");
        let written = rustix::fs::openat(
            &open_folder,
            late_file,
            rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::CREATE | rustix::fs::OFlags::TRUNC,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .expect("late file");
        std::io::Write::write_all(&mut std::fs::File::from(written), LATE_BYTES)
            .expect("late write");

        if interrupted {
            drop(staged);
        } else {
            let refused = staged.delete().expect_err("the late file must stop the deletion");
            assert!(refused.to_string().contains(late_file), "{refused}");
        }
        let kept = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");
        assert!(kept.recovered_staged_paths.is_empty());
        let staging = kept
            .unrecovered_staged_paths
            .iter()
            .map(PathBuf::from)
            .find(|path| path.join(STAGED_CHECKOUT_DIRECTORY).is_dir())
            .expect("the kept checkout must be named");
        let late = staging.join(STAGED_CHECKOUT_DIRECTORY).join(late_file);
        assert_eq!(std::fs::read(&late).expect("late file kept"), LATE_BYTES);

        std::fs::remove_file(&late).expect("late file moved away");
        let recovered = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must run");
        assert_eq!(recovered.recovered_staged_paths.len(), 1);
        assert!(!staging.exists());
        assert!(!fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY).exists());
    }
}

#[cfg(unix)]
#[test]
fn prune_reports_a_record_whose_staged_checkout_identity_was_replaced() {
    let fixture = build_fixture("recorded-removal-replaced");
    let removal = recorded_removal(&fixture);
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    let moved = tempfile::tempdir().expect("other directory must be created");
    std::fs::rename(&staged, moved.path().join("original")).expect("checkout must be moved away");
    std::fs::create_dir(&staged).expect("replacement must be created");
    std::fs::write(staged.join("keep"), b"unrelated").expect("replacement file must be written");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert!(result.recovered_staged_paths.is_empty());
    assert!(result.unrecovered_staged_paths.contains(&removal.marker.to_str().unwrap().to_owned()));
    assert!(
        result.unrecovered_staged_paths.contains(&removal.staging.to_str().unwrap().to_owned())
    );
    assert!(staged.join("keep").exists());
}

#[cfg(unix)]
#[test]
fn prune_reports_a_forged_record_with_matching_inodes_but_no_gitlink() {
    let fixture = build_fixture("recorded-removal-forged");
    let removal = recorded_removal(&fixture);
    let outside = tempfile::tempdir().expect("original checkout holder must be created");
    std::fs::rename(&removal.checkout, outside.path().join("original"))
        .expect("checkout must be moved away");
    let forged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::create_dir(&forged).expect("unrelated directory must be created");
    std::fs::write(forged.join("keep"), b"unrelated").expect("unrelated file must be written");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&removal.marker).unwrap()).unwrap();
    record["checkout_identity"] = removal_identity(&forged);
    std::fs::write(&removal.marker, serde_json::to_vec(&record).unwrap())
        .expect("forged record must be written");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert!(result.recovered_staged_paths.is_empty());
    assert!(result.unrecovered_staged_paths.contains(&removal.marker.to_str().unwrap().to_owned()));
    assert!(forged.join("keep").exists());
}

#[cfg(unix)]
#[test]
fn prune_replays_registration_only_removal_with_inaccessible_checkout() {
    let crash_points = [false, true];
    assert_eq!(crash_points.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD);
    for access_restored in [false, true] {
        for admin_staged in crash_points {
            let fixture =
                build_fixture(&format!("registration-only-admin-{access_restored}-{admin_staged}"));
            let outside = tempfile::tempdir().expect("outside parent must be created");
            let checkout = outside
                .path()
                .canonicalize()
                .expect("canonical outside parent")
                .join(FEATURE_WORKTREE_PATH);
            let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
            std::fs::remove_file(&removal.marker).expect("checkout record must be removed");
            std::fs::remove_dir(&removal.staging).expect("empty staging must be removed");
            let marker =
                removal.marker.parent().unwrap().join(removal.staged_admin.file_name().unwrap());
            let record = serde_json::json!({
                "version": REMOVAL_RECORD_VERSION,
                "checkout": removal.checkout,
                "admin": removal.admin,
                "staged_admin": removal.staged_admin,
                "admin_identity": removal_identity(&removal.admin),
                "registration_only": true,
            });
            std::fs::write(&marker, serde_json::to_vec(&record).unwrap())
                .expect("registration record must be written");
            if admin_staged {
                std::fs::rename(&removal.admin, &removal.staged_admin)
                    .expect("admin must be staged");
            }
            let mut denied = Some(RestorePermissions::deny(removal.checkout.clone()));
            if access_restored {
                drop(denied.take());
            }
            let result =
                git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");

            assert_eq!(
                result.recovered_staged_paths,
                vec![removal.staged_admin.to_str().unwrap().to_owned()]
            );
            assert!(result.unrecovered_staged_paths.is_empty());
            assert!(!marker.exists());
            assert_eq!(removal.admin.exists(), access_restored);
            assert!(!removal.staged_admin.exists());
            drop(denied);
            assert!(removal.checkout.is_dir(), "registration recovery must preserve checkout");
            let records = git_engine::list_worktrees(repo_path(&fixture)).unwrap();
            let expected_count = if access_restored {
                EXPECTED_WORKTREE_COUNT_AFTER_ADD
            } else {
                EXPECTED_PRUNED_WORKTREE_COUNT
            };
            assert_eq!(records.len(), expected_count);
            if access_restored {
                assert!(records.iter().any(|record| {
                    record.path == removal.checkout.to_str().unwrap()
                        && record.unavailable_reason.is_none()
                }));
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn registration_only_removal_preserves_inaccessible_checkout_and_admin_modules() {
    let fixture = build_fixture("registration-only-preserves-admin");
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        checkout.to_str().expect("checkout path must be UTF-8"),
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("linked worktree must be created");
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let module_file = admin.join(MODULES_DIRECTORY).join(SUBMODULE_DIRECTORY).join(SUBMODULE_FILE);
    std::fs::create_dir_all(module_file.parent().unwrap()).unwrap();
    std::fs::write(&module_file, "retained module object\n").unwrap();
    let restore = RestorePermissions::deny(checkout.clone());

    let blocked =
        git_engine::remove_worktree_registration(repo_path(&fixture), &added.worktree.path)
            .expect_err("admin modules must block registration-only removal");
    assert!(matches!(blocked, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert_eq!(std::fs::read_to_string(&module_file).unwrap(), "retained module object\n");
    assert!(admin.is_dir());

    std::fs::remove_dir_all(admin.join(MODULES_DIRECTORY)).unwrap();
    git_engine::remove_worktree_registration(repo_path(&fixture), &added.worktree.path)
        .expect("registration-only removal must complete");
    assert!(!admin.exists());
    drop(restore);
    assert!(checkout.is_dir());
    let records = git_engine::list_worktrees(repo_path(&fixture)).unwrap();
    assert_eq!(records.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    assert!(!records.iter().any(|record| record.path == added.worktree.path));
}

#[cfg(unix)]
#[test]
fn remove_worktree_requires_repository_record_before_staging_checkout_or_admin() {
    let checkout_states = [true, false];
    assert_eq!(checkout_states.len(), 2);
    for checkout_exists in checkout_states {
        let fixture = build_fixture(&format!("record-required-{checkout_exists}"));
        let added = git_engine::add_worktree(
            repo_path(&fixture),
            FEATURE_WORKTREE_NAME,
            FEATURE_WORKTREE_PATH,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("linked worktree must be created");
        let checkout = PathBuf::from(added.worktree.path);
        let admin =
            fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
        if !checkout_exists {
            std::fs::remove_dir_all(&checkout).expect("checkout must be removed");
        }
        let outside = tempfile::tempdir().expect("outside directory must be created");
        let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
        std::os::unix::fs::symlink(outside.path(), &recovery)
            .expect("recovery symlink must be created");

        let result =
            git_engine::remove_worktree(repo_path(&fixture), checkout.to_str().unwrap(), 0);

        assert!(result.is_err());
        assert_eq!(checkout.exists(), checkout_exists);
        assert!(admin.exists());
        assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    }
}

#[cfg(unix)]
#[test]
fn prune_recovers_after_crash_with_quarantine_in_recorded_holder() {
    let fixture = build_fixture("prune-recorded-holder-after-crash");
    let checkout = fixture.path.join(FEATURE_WORKTREE_PATH);
    let staging_root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let holder_path = std::cell::RefCell::new(None);

    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine_with(
            &stage,
            &quarantine,
            git_engine::staged_directory_removal::StagedQuarantineIdentity {
                staged: (staged.dev(), staged.ino()),
                quarantine: (quarantined.dev(), quarantined.ino()),
                stage_token: Some((stage_token_metadata.dev(), stage_token_metadata.ino())),
                sidecar: None,
                holder: None,
            },
            REMOVAL_PROVENANCE_FILE,
            MACOS_FINDER_FILE,
            |holder| {
                assert!(quarantine.is_dir());
                *holder_path.borrow_mut() = Some(holder.path.clone());
                let record = serde_json::to_vec(&serde_json::json!({
                    "repository_identity": fixture.repo.commondir().canonicalize()?,
                    "original_checkout": checkout,
                    "admin": admin,
                    "staging_directory": stage,
                    "token": token,
                    "quarantine": {
                        "path": quarantine,
                        "staging_device": staged.dev(),
                        "staging_inode": staged.ino(),
                        "quarantine_device": quarantined.dev(),
                        "quarantine_inode": quarantined.ino(),
                        "stage_token_identity": [stage_token_metadata.dev(), stage_token_metadata.ino()],
                        "holder": holder,
                    },
                }))
                .map_err(std::io::Error::other)?;
                std::fs::write(&marker, record)?;
                std::fs::File::open(&marker)?.sync_all()?;
                std::fs::File::open(&recovery)?.sync_all()
            },
            |_, _| -> std::io::Result<()> { panic!("simulated crash after quarantine move") },
        );
    }));
    assert!(interrupted.is_err());
    let holder = holder_path.into_inner().unwrap();
    let moved = holder.join(quarantine.file_name().unwrap());
    assert!(!quarantine.exists());
    assert_eq!(std::fs::metadata(&moved).unwrap().ino(), quarantined.ino());

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!marker.exists());
    assert!(!holder.exists());
    assert!(!moved.exists());
    assert!(!quarantine.exists());
    assert!(!stage.exists());
}

#[cfg(unix)]
#[test]
fn prune_preserves_forged_quarantine_with_actual_token_and_sidecar_identities() {
    let fixture = build_fixture("prune-forged-quarantine-actual-identities");
    let checkout = fixture.path.join(FEATURE_WORKTREE_PATH);
    let staging_root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::write(stage.join(MACOS_FINDER_FILE), b"owned finder data").unwrap();
    let staged_identity = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let quarantine_identity = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token).unwrap();
    let stage_token_identity = std::fs::metadata(&stage_token).unwrap();
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    let sidecar_content = b"unrelated finder data";
    std::fs::write(&sidecar, sidecar_content).unwrap();
    let sidecar_identity = std::fs::metadata(&sidecar).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
            "original_checkout": checkout,
            "admin": admin,
            "staging_directory": stage,
            "token": token,
            "quarantine": {
                "path": quarantine,
                "staging_device": staged_identity.dev(),
                "staging_inode": staged_identity.ino(),
                "quarantine_device": quarantine_identity.dev(),
                "quarantine_inode": quarantine_identity.ino(),
                "stage_token_identity": [stage_token_identity.dev(), stage_token_identity.ino()],
                "sidecar_identity": [sidecar_identity.dev(), sidecar_identity.ino()],
            },
        }))
        .unwrap(),
    )
    .unwrap();
    let marker_content = std::fs::read(&marker).unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(result.unrecovered_staged_paths.contains(&quarantine.to_string_lossy().into_owned()));
    assert_eq!(std::fs::read(&marker).unwrap(), marker_content);
    assert_eq!(std::fs::read(stage.join(REMOVAL_PROVENANCE_FILE)).unwrap(), token.as_bytes());
    assert_eq!(std::fs::read(stage.join(MACOS_FINDER_FILE)).unwrap(), b"owned finder data");
    assert_eq!(std::fs::read(&stage_token).unwrap(), token.as_bytes());
    assert_eq!(std::fs::read(&sidecar).unwrap(), sidecar_content);
    assert_eq!(std::fs::metadata(&sidecar).unwrap().ino(), sidecar_identity.ino());
    assert_eq!(std::fs::metadata(&quarantine).unwrap().ino(), quarantine_identity.ino());
}

#[cfg(unix)]
#[test]
fn prune_preserves_checkout_file_added_after_provenance_validation() {
    let fixture = build_fixture("prune-late-staged-checkout-file");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree created");
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    let staged_checkout = stage.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&checkout, &staged_checkout).unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
            "original_checkout": checkout,
            "admin": admin,
            "staging_directory": stage,
            "token": token,
        }))
        .unwrap(),
    )
    .unwrap();
    let late_file = staged_checkout.join("late-user-file");
    let result = git_engine::prune_worktrees_with(repo_path(&fixture), |_| {
        std::fs::write(&late_file, b"keep")
    })
    .expect("late file is reported per path");

    assert_eq!(result.pruned_registrations.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    assert!(result.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(result.unrecovered_staged_paths.contains(&stage.to_string_lossy().into_owned()));
    assert!(
        result.staged_path_outcomes.iter().any(|outcome| outcome.path == stage.to_string_lossy()
            && outcome.status == git_engine::StagedPathStatus::RequiresAttention)
    );
    assert_eq!(std::fs::read(&late_file).unwrap(), b"keep");
    assert!(staged_checkout.is_dir());
    assert!(marker.is_file());
}

#[test]
fn remove_worktree_refuses_a_mismatched_gitlink_without_changes() {
    let fixture = build_fixture("remove-mismatched-gitlink");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    std::fs::write(
        checkout.join(GITLINK_FILE),
        format!("gitdir: {}\n", fixture.repo.commondir().display()),
    )
    .expect("gitlink must be writable");
    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 1)
        .expect_err("mismatched gitlink must be refused");
    assert!(matches!(error, Error::Worktree { operation: "remove", .. }));
    assert!(checkout.join(README_FILE).exists());
    assert!(admin.exists());
    fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).expect("registration must remain");
    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        listed.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
    );
}

#[test]
#[cfg(unix)]
fn remove_worktree_refuses_symlinked_registered_root_without_changes() {
    let fixture = build_fixture("remove-symlinked-root");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let actual = checkout.with_extension(ACTUAL_CHECKOUT_EXTENSION);
    std::fs::rename(checkout, &actual).expect("checkout must be movable");
    create_directory_symlink(&actual, checkout);

    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("symlinked root must be refused");
    assert!(
        matches!(error, Error::WorktreeRemoveSymlink { worktree_path } if worktree_path == added.worktree.path)
    );
    assert!(
        std::fs::symlink_metadata(checkout).expect("symlink must remain").file_type().is_symlink()
    );
    assert!(actual.join(README_FILE).exists());
    fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).expect("registration must remain");
    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        listed.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
    );
}

#[test]
fn remove_worktree_rejects_dirty_files_and_preserves_them() {
    let fixture = build_fixture("remove-dirty");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let linked_path = worktree_path(&fixture, FEATURE_WORKTREE_PATH);
    std::fs::write(linked_path.join("README.md"), "changed\n")
        .expect("tracked file must be writable");
    std::fs::write(linked_path.join(DIRTY_FILE), "untracked\n")
        .expect("untracked file must be writable");

    let state = git_engine::get_worktree_state(repo_path(&fixture), &added.worktree.path)
        .expect("dirty worktree state must be available");
    let dirty_entry_count = state.status.entries.len();
    assert!(
        dirty_entry_count >= 1,
        "expected a populated dirty-worktree status, got {dirty_entry_count} entries"
    );
    assert_eq!(
        dirty_entry_count, EXPECTED_DIRTY_STATUS_ENTRY_COUNT,
        "dirty worktree status must include every changed path"
    );
    assert!(
        state.status.entries.iter().any(|entry| entry.path == "README.md"),
        "dirty worktree status must include the modified tracked file"
    );
    assert!(
        state.status.entries.iter().any(|entry| entry.path == DIRTY_FILE),
        "dirty worktree status must include the untracked file"
    );

    let err = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("dirty worktree removal must be rejected");
    let expected_worktree_path = added.worktree.path.clone();
    assert!(matches!(
        &err,
        Error::WorktreeRemoveDirtyCounts { worktree_path, modified: 1, untracked: 1 }
            if worktree_path == &expected_worktree_path
    ));
    assert_eq!(
        err.to_string(),
        format!(
            "'{expected_worktree_path}' contains 1 modified and 1 untracked paths, use --force to delete it"
        )
    );
    assert_eq!(
        std::fs::read_to_string(linked_path.join("README.md")).expect("tracked file must survive"),
        "changed\n"
    );
    assert_eq!(
        std::fs::read_to_string(linked_path.join(DIRTY_FILE)).expect("untracked file must survive"),
        "untracked\n"
    );

    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 1)
        .expect("forced removal of a dirty worktree must succeed");
    assert_eq!(removed.worktree.branch_name.as_deref(), Some(FEATURE_BRANCH));
    assert!(!linked_path.exists());
}

#[test]
fn remove_worktree_allows_ignored_tree_without_force() {
    let fixture = build_fixture("remove-ignored-only");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(fixture.repo.path().join("info/exclude"), "build/\n").unwrap();
    let ignored = Path::new(&added.worktree.path).join("build/deep/output");
    std::fs::create_dir_all(ignored.parent().unwrap()).unwrap();
    std::fs::write(&ignored, "generated").unwrap();
    let removed =
        git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0).unwrap();
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(!Path::new(&added.worktree.path).exists());
}

#[test]
fn remove_worktree_refuses_admin_modules_directory_without_deleting_anything() {
    let fixture = build_fixture("remove-admin-modules");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let module_file = admin.join(MODULES_DIRECTORY).join(SUBMODULE_DIRECTORY).join(SUBMODULE_FILE);
    std::fs::create_dir_all(module_file.parent().unwrap()).unwrap();
    std::fs::write(&module_file, "retained module object\n").unwrap();

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &WorktreeRemoveWithBranchRequest {
            worktree_path: added.worktree.path.clone(),
            branch_name: FEATURE_BRANCH.to_owned(),
        },
    )
    .unwrap();
    assert!(!consequence.blockers.is_empty());
    assert!(
        consequence
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ConsequenceBlocker::NestedRepository { .. }))
    );

    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("admin submodule data must prevent unforced removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert_eq!(std::fs::read_to_string(&module_file).unwrap(), "retained module object\n");
    assert!(Path::new(&added.worktree.path).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn remove_worktree_refuses_untracked_nested_repository() {
    let fixture = build_fixture("remove-untracked-repository");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let nested = Path::new(&added.worktree.path).join("nested");
    Repository::init(&nested).unwrap();
    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("an untracked nested repository must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(nested.join(GITLINK_FILE).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn remove_worktree_still_refuses_a_locked_worktree_with_force() {
    let fixture = build_fixture("remove-locked-forced");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &WorktreeLockRequest {
            worktree_path: added.worktree.path.clone(),
            locked: true,
            reason: None,
        },
    )
    .expect("worktree lock must succeed");

    let expected_worktree_path = added.worktree.path.clone();
    let err = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 1)
        .expect_err("a single force must not override a locked worktree");
    assert!(matches!(
        &err,
        Error::WorktreeRemoveLocked { worktree_path } if worktree_path == &expected_worktree_path
    ));
    assert!(worktree_path(&fixture, FEATURE_WORKTREE_PATH).exists());
}

#[test]
fn remove_worktree_double_force_overrides_a_locked_worktree_like_git() {
    let fixture = build_fixture("remove-locked-double-forced");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &WorktreeLockRequest {
            worktree_path: added.worktree.path.clone(),
            locked: true,
            reason: None,
        },
    )
    .expect("worktree lock must succeed");

    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 2)
        .expect("a doubled force must override a locked worktree, matching git's -f -f");
    assert_eq!(removed.worktree.branch_name.as_deref(), Some(FEATURE_BRANCH));
    assert!(!worktree_path(&fixture, FEATURE_WORKTREE_PATH).exists());
}

#[test]
fn remove_worktree_refuses_the_main_worktree_with_the_main_worktree_error() {
    let fixture = build_fixture("remove-main");

    let err = git_engine::remove_worktree(repo_path(&fixture), repo_path(&fixture), 0)
        .expect_err("the main worktree must never be removable");
    assert!(matches!(err, Error::Worktree { operation: "remove", .. }), "unexpected error: {err}");
    assert_eq!(
        err.to_string(),
        "worktree operation 'remove' failed: the repository's main worktree cannot be removed",
        "the main worktree refusal must not be remapped to a not-a-working-tree error"
    );
    assert!(fixture.path.exists());
}

#[test]
fn list_worktrees_from_bare_repository_includes_linked_worktree() {
    let fixture = build_bare_fixture("bare-list");
    let registered_worktree_population =
        fixture.repo.worktrees().expect("bare fixture worktrees must enumerate").iter().count();
    assert!(
        registered_worktree_population >= MINIMUM_LINKED_WORKTREE_POPULATION,
        "expected a linked worktree in the bare fixture, got {registered_worktree_population}"
    );

    let bare_path = fixture.bare_path.to_str().expect("bare path must be valid UTF-8");
    let worktrees = git_engine::list_worktrees(bare_path).expect("bare worktrees must list");
    assert_eq!(
        worktrees.len(),
        registered_worktree_population,
        "bare worktree listing must include every registered linked worktree"
    );
    let expected_linked_path = fixture.linked_path.to_string_lossy().into_owned();
    assert!(
        worktrees.iter().any(|worktree| worktree.path == expected_linked_path),
        "bare worktree listing must include the linked worktree"
    );
}

#[test]
fn batch_worktree_states_match_individual_reads_and_reject_unregistered_paths() {
    let fixture = build_fixture("batch-states");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let paths = vec![
        added.worktree.path.clone(),
        repo_path(&fixture).to_owned(),
        fixture.path.join("unregistered").to_string_lossy().into_owned(),
    ];
    let states = git_engine::get_worktree_states_with_hook(
        repo_path(&fixture),
        &paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect("batch read must succeed");
    assert_population_and_count(states.len(), paths.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD);
    for (requested, entry) in paths.iter().zip(&states) {
        assert_eq!(&entry.path, requested);
    }
    for entry in &states[..EXPECTED_WORKTREE_COUNT_AFTER_ADD] {
        let individual = git_engine::get_worktree_state(repo_path(&fixture), &entry.path)
            .expect("registered state must be readable");
        let batched = entry.state.as_ref().expect("registered batch state must be readable");
        assert_eq!(batched.worktree.path, individual.worktree.path);
        assert_eq!(batched.worktree.is_current, individual.worktree.is_current);
        assert_eq!(batched.status.head_sha, individual.status.head_sha);
        assert!(entry.error.is_none());
    }
    let relative = git_engine::get_worktree_states_with_hook(
        repo_path(&fixture),
        &[FEATURE_WORKTREE_PATH.to_owned()],
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect("relative registered worktree state must load");
    assert_eq!(relative.len(), 1);
    assert_eq!(relative[0].path, added.worktree.path);
    assert_eq!(
        relative[0].state.as_ref().expect("relative state must be available").worktree.path,
        added.worktree.path
    );
    assert!(relative[0].error.is_none());
    assert!(states[EXPECTED_WORKTREE_COUNT_AFTER_ADD].state.is_none());
    assert!(states[EXPECTED_WORKTREE_COUNT_AFTER_ADD].error.is_some());
    assert!(states[EXPECTED_WORKTREE_COUNT_AFTER_ADD].unavailable_reason.is_none());
    assert!(
        states[EXPECTED_WORKTREE_COUNT_AFTER_ADD]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("no worktree matches"))
    );
}

#[test]
fn get_worktree_state_reports_a_deleted_but_unpruned_worktree_as_missing() {
    let fixture = build_fixture("deleted-not-pruned");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        PRUNABLE_WORKTREE_NAME,
        PRUNABLE_WORKTREE_PATH,
        PRUNABLE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    assert!(!added.worktree.prunable, "a freshly added worktree must not be prunable");
    std::fs::remove_dir_all(worktree_path(&fixture, PRUNABLE_WORKTREE_PATH))
        .expect("worktree directory must be removable");

    let state = git_engine::get_worktree_state(repo_path(&fixture), &added.worktree.path)
        .expect("a deleted-but-registered worktree must still report a typed state");
    assert!(state.worktree.prunable, "the worktree must now be reported as prunable");
    assert_eq!(
        state.worktree.unavailable_reason,
        Some(shared_types::WorktreeUnavailableReason::Missing)
    );
    assert!(!state.worktree.is_current, "a deleted worktree must not be reported as current");
    assert!(state.status.head.is_none(), "a missing worktree must not report a head ref");
    assert!(state.status.head_sha.is_none(), "a missing worktree must not report a head sha");
    assert!(state.status.entries.is_empty(), "a missing worktree must not report status entries");

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let missing = worktrees.iter().find(|worktree| worktree.path == added.worktree.path).unwrap();
    assert_eq!(missing.unavailable_reason, Some(shared_types::WorktreeUnavailableReason::Missing));
    assert!(missing.prunable, "a missing registration must be listed as prunable");
}

#[test]
fn prune_removes_only_the_missing_registration_beside_a_healthy_one() {
    let fixture = build_fixture("missing-beside-healthy");
    let healthy = git_engine::add_worktree(
        repo_path(&fixture),
        HEALTHY_WORKTREE_NAME,
        HEALTHY_WORKTREE_PATH,
        HEALTHY_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("healthy worktree must be created");
    let missing = git_engine::add_worktree(
        repo_path(&fixture),
        PRUNABLE_WORKTREE_NAME,
        PRUNABLE_WORKTREE_PATH,
        PRUNABLE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    std::fs::remove_dir_all(worktree_path(&fixture, PRUNABLE_WORKTREE_PATH))
        .expect("worktree directory must be removable");
    let listed = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        listed.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_TWO_ADDS,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let pruned = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must not fail");
    assert_eq!(pruned.pruned_registrations.len(), 1);
    assert_eq!(pruned.pruned_registrations[0].path, missing.worktree.path);
    let after = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_eq!(after.len(), listed.len() - 1);
    let survivor = after
        .iter()
        .find(|worktree| worktree.path == healthy.worktree.path)
        .expect("the healthy worktree must survive");
    assert!(!survivor.prunable);
    assert!(survivor.unavailable_reason.is_none());
}

#[test]
fn worktree_paths_reject_traversal_and_absolute_escapes() {
    let fixture = build_fixture("path-validation");

    let traversal = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "../escape",
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("traversal must be rejected");
    assert!(matches!(traversal, Error::Worktree { .. }));

    let absolute = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "/private/tmp/escape",
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("absolute escape must be rejected");
    assert!(matches!(absolute, Error::Worktree { .. }));

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_PRIMARY_WORKTREE_COUNT,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
}

#[test]
fn user_chosen_worktree_paths_support_siblings_and_lifecycle() {
    let fixture = build_fixture("placement-policy");
    let sibling = fixture.path.with_extension("linked");
    let _ = std::fs::remove_dir_all(&sibling);
    let relative =
        format!("../{}", sibling.file_name().expect("sibling name").to_str().expect("UTF-8"));
    let contained = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        &relative,
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("contained placement must reject siblings");
    assert!(matches!(contained, Error::Worktree { .. }));
    assert!(!sibling.exists());
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        &relative,
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::UserChosenPath,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("user chosen sibling must be accepted");
    assert_eq!(added.worktree.path, sibling.to_str().expect("UTF-8"));
    let state = git_engine::get_worktree_state(repo_path(&fixture), &relative)
        .expect("relative sibling state must resolve");
    assert_eq!(state.worktree.path, added.worktree.path);
    let locked = git_engine::set_worktree_lock(
        repo_path(&fixture),
        &WorktreeLockRequest { worktree_path: relative.clone(), locked: true, reason: None },
    )
    .expect("relative sibling lock must resolve");
    assert!(locked.worktree.locked);
    git_engine::set_worktree_lock(
        repo_path(&fixture),
        &WorktreeLockRequest { worktree_path: relative.clone(), locked: false, reason: None },
    )
    .expect("relative sibling unlock must resolve");
    let removed = git_engine::remove_worktree(repo_path(&fixture), &relative, 0)
        .expect("relative sibling removal must resolve");
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(!sibling.exists());
}

#[test]
fn failed_worktree_add_rolls_back_parents_branch_and_admin_files() {
    let fixture = build_fixture("nested-rollback");
    let too_long = "x".repeat(256);
    let head = fixture.repo.head().expect("HEAD").peel_to_commit().expect("commit");
    let tree = head.tree().expect("tree");
    let mut builder = fixture.repo.treebuilder(Some(&tree)).expect("tree builder");
    let blob = fixture.repo.blob(b"uncheckoutable\n").expect("blob");
    builder.insert(&too_long, blob, 0o100644).expect("long tree entry");
    let invalid_tree = fixture.repo.find_tree(builder.write().expect("tree oid")).expect("tree");
    let signature = test_signature();
    fixture
        .repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "uncheckoutable tree",
            &invalid_tree,
            &[&head],
        )
        .expect("commit with long tree entry");
    let nested = fixture.path.join("new-parent").join("deeper");
    let target = nested.join("linked");
    let admin_root = fixture.repo.commondir().join("worktrees");
    assert!(!admin_root.exists());
    let admin = admin_root.join(FEATURE_WORKTREE_NAME);
    let error = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        target.strip_prefix(&fixture.path).expect("relative target").to_str().expect("UTF-8"),
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("checkout of overlong tree entry must fail after branch creation");
    assert!(matches!(error, Error::Git { .. }));
    assert!(!target.exists());
    assert!(!fixture.path.join("new-parent").exists());
    assert!(!admin.exists());
    assert!(!admin_root.exists());
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, git2::BranchType::Local).is_err());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
}

#[test]
fn worktree_paths_reject_symlink_escapes() {
    let fixture = build_fixture("symlink-escape");
    let escape_target = std::env::temp_dir()
        .join(format!("ngg-git-engine-test-worktrees-{ESCAPE_TARGET}-{}", process::id()));
    let _ = std::fs::remove_dir_all(&escape_target);
    std::fs::create_dir_all(&escape_target).expect("escape target must be creatable");
    let link_path = worktree_path(&fixture, ESCAPE_LINK);
    create_directory_symlink(&escape_target, &link_path);

    let err = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        &format!("{ESCAPE_LINK}/child"),
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("symlink escape must be rejected");
    assert!(matches!(err, Error::Worktree { .. }));
    assert!(!escape_target.join("child").exists(), "escape target must remain unchanged");

    std::fs::remove_dir_all(&escape_target).expect("escape target must be removable");
}

#[test]
fn worktree_paths_reject_a_dangling_symlink() {
    let fixture = build_fixture("dangling-symlink");
    let dangling_target = std::env::temp_dir()
        .join(format!("ngg-git-engine-test-worktrees-{DANGLING_TARGET}-{}", process::id()));
    let _ = std::fs::remove_dir_all(&dangling_target);
    let link_path = worktree_path(&fixture, DANGLING_LINK);
    create_directory_symlink(&dangling_target, &link_path);

    assert!(
        std::fs::symlink_metadata(&link_path)
            .expect("the fixture link must be present")
            .file_type()
            .is_symlink(),
        "the fixture must be a symbolic link for this test to mean anything"
    );
    assert!(
        !dangling_target.exists(),
        "the fixture link must dangle for this test to mean anything"
    );

    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        DANGLING_LINK,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("a dangling symlink must be refused by path validation");
    match added {
        Error::Worktree { operation: "add", detail } => assert!(
            detail.contains(UNRESOLVABLE_ANCESTOR_FRAGMENT),
            "expected the ancestor check to refuse the path, got: {detail}"
        ),
        other => panic!("expected an add refusal, got {other:?}"),
    }
    assert!(!dangling_target.exists(), "no directory may be created at the dangling target");

    let state = git_engine::get_worktree_state(repo_path(&fixture), DANGLING_LINK)
        .expect_err("a dangling symlink must be refused before the path is canonicalized");
    assert!(
        matches!(state, Error::Worktree { operation: "state", .. }),
        "expected the state operation itself to refuse the path, got {state:?}"
    );
}

#[test]
fn worktree_names_reject_paths_and_control_characters() {
    let fixture = build_fixture("name-validation");
    let rejected_names = [
        "../escape",
        "feature..escape",
        "/private/tmp/escape",
        "nested/name",
        "nested\\name",
        "control\u{7f}name",
    ];
    let rejection_categories: [fn(&str) -> bool; 5] = [
        |name| {
            Path::new(name)
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        },
        |name| name.contains(".."),
        |name| Path::new(name).is_absolute(),
        |name| name.contains(['/', '\\']),
        |name| name.chars().any(char::is_control),
    ];
    let category_population = rejection_categories
        .iter()
        .filter(|category| rejected_names.iter().any(|name| category(name)))
        .count();
    assert_eq!(
        category_population,
        rejection_categories.len(),
        "every rejected worktree-name category must be represented"
    );
    assert!(
        rejected_names.len() >= category_population,
        "rejected worktree-name cases must cover every represented category"
    );

    for name in rejected_names {
        let err = git_engine::add_worktree(
            repo_path(&fixture),
            name,
            FEATURE_WORKTREE_PATH,
            FEATURE_BRANCH,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect_err("invalid worktree name must be rejected");
        assert!(matches!(err, Error::Worktree { .. }));
    }
}

#[cfg(unix)]
const UNPRIVILEGED_UID: u32 = 65534;
#[cfg(unix)]
const WORLD_WRITABLE_MODE: u32 = 0o777;
#[cfg(unix)]
const READ_ONLY_DIRECTORY_MODE: u32 = 0o555;
#[cfg(unix)]
const ROOT_EFFECTIVE_UID: u32 = 0;
#[cfg(unix)]
const SINGLE_TEST_PASSED: &str = "1 passed";
#[cfg(unix)]
const FORCE_REMOVE_IGNORED_TREE: u8 = 1;
#[cfg(unix)]
const READ_ONLY_OUTER: &str = "locked";
#[cfg(unix)]
const READ_ONLY_INNER: &str = "nested";
#[cfg(unix)]
const READ_ONLY_LEAF: &str = "leaf.txt";
#[cfg(unix)]
const REMOVE_READ_ONLY_TEST: &str =
    "worktrees::remove_worktree_deletes_read_only_directories_without_leaving_staging";
#[cfg(unix)]
fn run_without_root(test_name: &str, scenario: fn()) {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};

    if rustix::process::geteuid().as_raw() != ROOT_EFFECTIVE_UID {
        scenario();
        return;
    }
    let scratch = tempfile::tempdir().expect("unprivileged scratch must be creatable");
    std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(WORLD_WRITABLE_MODE))
        .expect("unprivileged scratch must be writable");
    let output = process::Command::new(std::env::current_exe().expect("test binary must resolve"))
        .args([test_name, "--exact", "--nocapture"])
        .env("TMPDIR", scratch.path())
        .current_dir(scratch.path())
        .uid(UNPRIVILEGED_UID)
        .output()
        .expect("unprivileged test process must start");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains(SINGLE_TEST_PASSED), "{stdout}");
}

#[cfg(unix)]
fn create_read_only_tree(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let outer = root.join(READ_ONLY_OUTER);
    let inner = outer.join(READ_ONLY_INNER);
    std::fs::create_dir_all(&inner).expect("read-only tree must be creatable");
    std::fs::write(inner.join(READ_ONLY_LEAF), b"leaf").expect("read-only leaf must be writable");
    for directory in [&inner, &outer] {
        std::fs::set_permissions(
            directory,
            std::fs::Permissions::from_mode(READ_ONLY_DIRECTORY_MODE),
        )
        .expect("directory must become read-only");
    }
    outer
}

#[cfg(unix)]
fn staging_leftovers(fixture: &Fixture) -> Vec<String> {
    let mut leftovers = Vec::new();
    for directory in [fixture.path.clone(), fixture.repo.commondir().to_path_buf()] {
        let entries = std::fs::read_dir(&directory)
            .expect("staging parent must be readable")
            .collect::<Result<Vec<_>, _>>()
            .expect("staging parent entries must be readable");
        assert!(!entries.is_empty());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(CHECKOUT_STAGING_PREFIX) || name.starts_with(ADMIN_STAGING_PREFIX) {
                leftovers.push(entry.path().to_string_lossy().into_owned());
            }
        }
    }
    leftovers
}

#[cfg(unix)]
fn remove_read_only_scenario() {
    let fixture = build_fixture("remove-read-only");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let locked = create_read_only_tree(checkout);
    assert!(locked.is_dir());

    git_engine::remove_worktree(
        repo_path(&fixture),
        &added.worktree.path,
        FORCE_REMOVE_IGNORED_TREE,
    )
    .expect("worktree with read-only directories must be removed");

    assert!(!checkout.exists());
    assert_eq!(staging_leftovers(&fixture), Vec::<String>::new());
    assert!(!fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY).exists());
    assert!(!fixture.path.join(REMOVAL_STAGING_DIRECTORY).exists());
}

#[cfg(unix)]
#[test]
fn remove_worktree_deletes_read_only_directories_without_leaving_staging() {
    run_without_root(REMOVE_READ_ONLY_TEST, remove_read_only_scenario);
}
