use std::{
    path::{Path, PathBuf},
    process,
};

#[cfg(unix)]
const GUEST_SETUP_STAGE_RACE_SUFFIX: &str = "1-1";

#[test]
fn guest_setup_merge_stage_contract_matches_guest_service() {
    let service = include_str!("../../../nix/guest-task-service.c");
    let definitions = service
        .lines()
        .filter_map(|line| line.strip_prefix("#define "))
        .filter_map(|line| line.split_once(' '))
        .collect::<std::collections::BTreeMap<_, _>>();
    let expected = [
        ("SETUP_MERGE_STAGE_PREFIX", git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX),
        ("SETUP_MERGE_BUILDING", git_engine::GUEST_SETUP_MERGE_BUILDING),
        ("SETUP_MERGE_NEXT", git_engine::GUEST_SETUP_MERGE_NEXT),
        ("SETUP_MERGE_OLD", git_engine::GUEST_SETUP_MERGE_OLD),
        ("SETUP_MERGE_INSTALL", git_engine::GUEST_SETUP_MERGE_INSTALL),
        ("SETUP_MERGE_DELETE", git_engine::GUEST_SETUP_MERGE_DELETE),
        ("SETUP_MERGE_READY", git_engine::GUEST_SETUP_MERGE_READY),
        ("SETUP_MERGE_SETTLED", git_engine::GUEST_SETUP_MERGE_SETTLED),
    ];
    let actual =
        definitions.keys().filter(|name| expected.iter().any(|(key, _)| **name == *key)).count();
    assert_eq!(actual, expected.len());
    for (name, value) in expected {
        assert_eq!(definitions.get(name).copied(), Some(format!("\"{value}\"").as_str()));
    }
}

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

#[cfg(unix)]
#[test]
fn guest_setup_merge_rejects_nested_entry_vanishing_before_unlink() {
    let root = tempfile::tempdir().expect("stage parent");
    let stage = root.path().join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_RACE_SUFFIX
    ));
    let next = stage.join(git_engine::GUEST_SETUP_MERGE_NEXT);
    std::fs::create_dir_all(&next).expect("next directory");
    std::fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"")
        .expect("building marker");
    let nested = next.join("config");
    std::fs::write(&nested, b"config").expect("nested file");
    let metadata = std::fs::metadata(&stage).expect("stage metadata");
    let error = git_engine::staged_directory_removal::remove_staged_directory_tree_no_follow_with(
        &stage,
        (metadata.dev(), metadata.ino()),
        |path| {
            if path == nested {
                std::fs::remove_file(&nested)?;
            }
            Ok(())
        },
    )
    .expect_err("vanished nested entry must stop recovery");
    assert!(error.to_string().contains(&nested.display().to_string()));
    assert!(stage.is_dir());
    assert!(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING).is_file());
    git_engine::staged_directory_removal::remove_staged_directory_tree_no_follow(
        &stage,
        (metadata.dev(), metadata.ino()),
    )
    .expect("retry after vanished entry");
    assert!(!stage.exists());
}

#[path = "../src/staged_admin_removal.rs"]
mod staged_admin_removal;

use git2::{Repository, Signature, StatusOptions, WorktreeAddOptions};
use shared_errors::Error;
#[cfg(unix)]
use shared_types::WorktreeUnavailableReason;
use shared_types::{ConsequenceBlocker, WorktreeLockRequest, WorktreeRemoveWithBranchRequest};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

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

#[test]
fn metadata_directory_resolves_the_linked_worktree_inside_its_common_git_directory() {
    let fixture = build_bare_fixture("metadata-directory");
    let linked =
        git_engine::worktree_metadata_directory(fixture.linked_path.to_str().unwrap()).unwrap();
    assert_eq!(linked, fixture.bare_path.join("worktrees").join(FEATURE_WORKTREE_NAME));
    let common =
        git_engine::worktree_metadata_directory(fixture.bare_path.to_str().unwrap()).unwrap();
    assert_eq!(common, fixture.bare_path);
}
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
const MODULE_CONTENT: &[u8] = b"retained module object";
const README_FILE: &str = "README.md";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const GITLINK_FILE: &str = ".git";
#[cfg(unix)]
const GITDIR_FILE: &str = "gitdir";
const HEAD_FILE: &str = "HEAD";
const CORRUPT_WORKTREE_HEAD: &str = "invalid head\n";
const CHECKOUT_STAGING_PREFIX: &str = "gitvane-worktree-removal-";
const ADMIN_STAGING_PREFIX: &str = "gitvane-worktree-admin-removal-";
const REMOVAL_RECOVERY_DIRECTORY: &str = "gitvane-worktree-removal-recovery";
const REMOVAL_STAGING_DIRECTORY: &str = "gitvane-worktree-removal-staging";
const STAGED_CHECKOUT_DIRECTORY: &str = "checkout";
const REMOVAL_PROVENANCE_FILE: &str = "provenance";
const REMOVAL_REPOSITORY_IDENTITY_FILE: &str = "repository-identity";
#[cfg(unix)]
const STAGED_DELETE_QUARANTINE_PREFIX: &str = "gitvane-staged-prune-";
#[cfg(unix)]
const QUARANTINE_STAGE_TOKEN_FILE: &str = "stage-token";
#[cfg(unix)]
const SAVED_QUARANTINE_NAME: &str = "saved-quarantine";
#[cfg(unix)]
const STAGED_TREE_DEPTH_CAP: usize = 128;
#[cfg(unix)]
const STAGED_TREE_DEPTH_COMPONENT: &str = "d";
#[cfg(unix)]
const STAGED_TREE_DEPTH_FILE: &str = "f";
#[cfg(unix)]
const STAGED_TREE_DEPTH_DETAIL_TEXT: &str = "staged tree reaches the maximum depth";
#[cfg(unix)]
const MERGE_CLEANUP_WORDING: &str = "merge cleanup";
#[cfg(unix)]
const EXPECTED_DEPTH_CAPPED_COUNT: usize = 1;
#[cfg(unix)]
const TEST_QUARANTINE_RECORD_FILE: &str = "quarantine-record";
#[cfg(unix)]
const TEST_PENDING_QUARANTINE_NAME: &str = "gitvane-staged-prune-0123456789abcdef0123456789abcdef";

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
#[cfg(target_os = "linux")]
const MAX_REMOVAL_PROVENANCE_BYTES: usize = 32 * 1024;
#[cfg(target_os = "linux")]
const QUOTED_PATH_COMPONENTS: usize = 15;
#[cfg(target_os = "linux")]
const QUOTED_PATH_COMPONENT_LENGTH: usize = 225;
#[cfg(target_os = "linux")]
const REMOVAL_PROVENANCE_TOO_LARGE: &str = "worktree removal provenance exceeds maximum length";
const MACOS_FINDER_FILE: &str = ".DS_Store";
const UNRECOVERABLE_STAGE_NAME: &str = "gitvane-worktree-removal-unrecoverable";
const RECOVERABLE_STAGE_NAME: &str = "gitvane-worktree-removal-recoverable";
const INVALID_UTF8_GITLINK: &[u8] = &[0xff];
const EXPECTED_REMOVAL_MARKER_COUNT: usize = 2;
#[cfg(unix)]
const EXPECTED_UNRECOVERED_NON_DIRECTORY_STAGING_ENTRIES: usize = 4;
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
const CONCURRENT_DELETE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
const CONCURRENT_DELETE_PARTICIPANTS: usize = 2;
const DIFFERENT_WORKTREE_DIRECTORY: &str = "checkout-with-different-name";
const SAVED_ADMIN_DIRECTORY: &str = "saved-registration";
#[cfg(unix)]
const INDEX_FILE: &str = "index";
#[cfg(unix)]
const REPLACED_ADMIN_CONTENT: &str = "substituted index\n";
#[cfg(unix)]
const ACTUAL_CHECKOUT_EXTENSION: &str = "actual";
const ESCAPE_LINK: &str = "escape-link";
const ESCAPE_TARGET: &str = "escape-target";
const DANGLING_LINK: &str = "dangling-link";
const DANGLING_TARGET: &str = "dangling-target";
const UNRESOLVABLE_ANCESTOR_FRAGMENT: &str = "ancestor cannot be canonicalized";
const EXPECTED_DIRTY_STATUS_ENTRY_COUNT: usize = 2;
const MINIMUM_LINKED_WORKTREE_POPULATION: usize = 1;
const ORDER_FIRST_WORKTREE_NAME: &str = "aaa-created-first";
const ORDER_FIRST_WORKTREE_PATH: &str = "aaa-created-first";
const ORDER_FIRST_BRANCH: &str = "zzz-branch";
const ORDER_SECOND_WORKTREE_NAME: &str = "zzz-created-second";
const ORDER_SECOND_WORKTREE_PATH: &str = "zzz-created-second";
const ORDER_SECOND_BRANCH: &str = "aaa-branch";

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

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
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

#[test]
fn current_worktree_branch_reads_only_the_opened_branch() {
    let fixture = build_fixture("current-branch");
    let expected = fixture.repo.head().expect("HEAD").shorthand().expect("branch").to_owned();
    assert_eq!(
        git_engine::current_worktree_branch(repo_path(&fixture)).expect("current branch"),
        git_engine::WorktreeBranch::Named(expected)
    );
}

#[test]
fn current_worktree_branch_reports_detached_head() {
    let fixture = build_fixture("current-detached");
    let head = fixture.repo.head().expect("HEAD").target().expect("commit");
    fixture.repo.set_head_detached(head).expect("detached HEAD");
    assert_eq!(
        git_engine::current_worktree_branch(repo_path(&fixture)).expect("current head"),
        git_engine::WorktreeBranch::Detached
    );
}

#[test]
fn current_worktree_branch_refuses_missing_path() {
    let fixture = build_fixture("current-missing");
    let missing = fixture.path.join("missing-worktree");
    assert!(git_engine::current_worktree_branch(missing.to_str().expect("missing path")).is_err());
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
fn unreadable_checkout_with_malformed_admin_head_remains_listed() {
    let fixture = build_fixture("unreadable-malformed-admin-head");
    let checkout_path = scratch_repo_path("unreadable-malformed-checkout");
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
    let admin_head = fixture
        .repo
        .commondir()
        .join(WORKTREE_ADMIN_DIRECTORY)
        .join(FEATURE_WORKTREE_NAME)
        .join(HEAD_FILE);
    std::fs::write(admin_head, CORRUPT_WORKTREE_HEAD).expect("malformed admin head");
    let _restore = RestorePermissions::deny(checkout_path);
    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let linked = worktrees
        .iter()
        .find(|worktree| worktree.path == added.worktree.path)
        .expect("linked worktree must remain listed");
    assert_eq!(linked.unavailable_reason, Some(WorktreeUnavailableReason::PermissionDenied));
    assert!(linked.branch_name.is_none());
    assert!(linked.head_oid.is_none());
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
fn list_worktrees_orders_main_first_then_linked_worktrees_alphabetically_by_branch() {
    let fixture = build_fixture("order");
    git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_FIRST_WORKTREE_NAME,
        ORDER_FIRST_WORKTREE_PATH,
        ORDER_FIRST_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("first worktree must be created");
    git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_SECOND_WORKTREE_NAME,
        ORDER_SECOND_WORKTREE_PATH,
        ORDER_SECOND_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("second worktree must be created");

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_TWO_ADDS,
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
    );

    assert_eq!(
        worktrees[0].path,
        repo_path(&fixture),
        "the repository's own worktree must remain first"
    );
    let branch_order: Vec<Option<&str>> =
        worktrees[1..].iter().map(|worktree| worktree.branch_name.as_deref()).collect();
    assert_eq!(
        branch_order,
        vec![Some(ORDER_SECOND_BRANCH), Some(ORDER_FIRST_BRANCH)],
        "linked worktrees must be ordered alphabetically by branch name"
    );
}

#[test]
fn remove_worktree_deletes_a_repository_relative_worktree() {
    let fixture = build_fixture("remove");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");

    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("worktree must be removed");
    assert_eq!(removed.worktree.branch_name.as_deref(), Some(FEATURE_BRANCH));
    assert!(!worktree_path(&fixture, FEATURE_WORKTREE_PATH).exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_PRIMARY_WORKTREE_COUNT,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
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
fn remove_worktree_from_a_linked_repository_removes_another_linked_worktree() {
    let fixture = build_fixture("remove-from-linked");
    let first = git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_FIRST_WORKTREE_NAME,
        ORDER_FIRST_WORKTREE_PATH,
        ORDER_FIRST_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("first worktree must be created");
    let second = git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_SECOND_WORKTREE_NAME,
        ORDER_SECOND_WORKTREE_PATH,
        ORDER_SECOND_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("second worktree must be created");
    let linked_repo = Repository::open(&first.worktree.path).expect("first worktree must open");
    assert!(linked_repo.is_worktree());
    let admin =
        linked_repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(ORDER_SECOND_WORKTREE_NAME);

    let removed = git_engine::remove_worktree(&first.worktree.path, &second.worktree.path, 0)
        .expect("another linked worktree must be removable");
    assert_eq!(removed.worktree.path, second.worktree.path);
    assert!(Path::new(&first.worktree.path).join(README_FILE).exists());
    assert!(!Path::new(&second.worktree.path).exists());
    assert!(!admin.exists());
    fixture.repo.find_worktree(ORDER_FIRST_WORKTREE_NAME).expect("first registration must remain");
    assert!(fixture.repo.find_worktree(ORDER_SECOND_WORKTREE_NAME).is_err());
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
fn remove_worktree_uses_a_unique_sibling_under_a_different_directory_root() {
    let fixture = build_fixture("remove-outside-root");
    let checkout_root = tempfile::tempdir().expect("checkout root must be creatable");
    let checkout = checkout_root.path().join(FEATURE_WORKTREE_PATH);
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        checkout.to_str().expect("checkout path must be UTF-8"),
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("external worktree must be created");
    assert_ne!(checkout_root.path(), fixture.repo.commondir().parent().unwrap());

    git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("external worktree must be removed");

    assert!(!checkout.exists());
    let sibling_entries =
        std::fs::read_dir(checkout_root.path()).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(sibling_entries.len(), 0);
    assert!(!fixture.repo.commondir().join(REMOVAL_STAGING_DIRECTORY).exists());
}

#[test]
fn remove_worktree_finishes_after_a_concurrent_staged_file_write() {
    let fixture = build_fixture("remove-concurrent-staged-file");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    let (stage_tx, stage_rx) = std::sync::mpsc::channel::<PathBuf>();
    let (written_tx, written_rx) = std::sync::mpsc::channel();
    let (racing_tx, racing_rx) = std::sync::mpsc::channel();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(CONCURRENT_DELETE_PARTICIPANTS));
    let writer_barrier = barrier.clone();
    let writer = std::thread::spawn(move || {
        let stage = stage_rx.recv().unwrap();
        let checkout = stage.join(STAGED_CHECKOUT_DIRECTORY);
        std::fs::write(checkout.join(MACOS_FINDER_FILE), b"finder").unwrap();
        written_tx.send(()).unwrap();
        writer_barrier.wait();
        let deadline = std::time::Instant::now() + CONCURRENT_DELETE_WAIT;
        loop {
            let Ok(entries) = std::fs::read_dir(&checkout) else {
                break;
            };
            let count = entries.count();
            if count < STAGED_DELETE_FIXTURE_FILES {
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::yield_now();
        }
        let mut writes_during_deletion = 0;
        for index in 0..CONCURRENT_STAGED_WRITES {
            if std::fs::write(checkout.join(format!("finder-{index}.DS_Store")), b"finder").is_ok()
            {
                writes_during_deletion += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        racing_tx.send((stage, writes_during_deletion)).unwrap();
    });
    let removal =
        git_engine::remove_worktree_with(repo_path(&fixture), &added.worktree.path, 0, |_| {
            let markers =
                std::fs::read_dir(&recovery).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
            assert_eq!(markers.len(), 1);
            let bytes = std::fs::read(markers[0].path()).unwrap();
            let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let path = PathBuf::from(record["staging"].as_str().unwrap());
            let checkout = path.join(STAGED_CHECKOUT_DIRECTORY);
            for index in 0..STAGED_DELETE_FIXTURE_FILES {
                std::fs::write(checkout.join(format!("fixture-{index}")), b"fixture").unwrap();
            }
            stage_tx.send(path).unwrap();
            written_rx.recv().unwrap();
            barrier.wait();
        });
    let (stage, writes_during_deletion) = racing_rx.recv().unwrap();
    writer.join().unwrap();
    assert!(writes_during_deletion > 0, "writer did not overlap deletion");
    removal.unwrap();
    assert!(!stage.exists());
    assert!(!Path::new(&added.worktree.path).exists());
    assert!(!recovery.exists());
}

#[test]
fn prune_finishes_a_legacy_staging_root_with_only_finder_metadata() {
    let fixture = build_fixture("prune-legacy-finder-root");
    let root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(MACOS_FINDER_FILE), b"finder").unwrap();
    let staged_population = std::fs::read_dir(&root).unwrap().count();
    assert!(staged_population > 0);

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(!root.exists());
    assert_eq!(
        result.staged_path_outcomes,
        vec![git_engine::StagedPathOutcome {
            path: root.to_str().unwrap().to_owned(),
            status: git_engine::StagedPathStatus::Completed,
            reason: None,
        }]
    );
    assert!(result.unrecovered_staged_paths.is_empty());
    #[cfg(unix)]
    {
        let siblings =
            std::fs::read_dir(&fixture.path).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        assert!(!siblings.is_empty());
        assert!(siblings.iter().all(|entry| {
            !entry.file_name().to_string_lossy().starts_with(STAGED_DELETE_QUARANTINE_PREFIX)
        }));
    }

    std::fs::create_dir(&root).unwrap();
    let replay = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();
    assert!(!root.exists());
    assert_eq!(
        replay.staged_path_outcomes,
        vec![git_engine::StagedPathOutcome {
            path: root.to_str().unwrap().to_owned(),
            status: git_engine::StagedPathStatus::Completed,
            reason: None,
        }]
    );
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

#[cfg(unix)]
#[test]
fn prune_reports_exhausted_legacy_root_removal() {
    let fixture = build_fixture("prune-legacy-finder-root-exhaustion");
    let root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(MACOS_FINDER_FILE), b"finder").unwrap();
    let mut attempts = 0;

    let result = git_engine::prune_worktrees_with_root_remove(
        repo_path(&fixture),
        |_| Ok(()),
        |_, name| {
            assert_eq!(name, root.file_name().unwrap());
            assert!(root.is_dir());
            assert!(!root.join(MACOS_FINDER_FILE).exists());
            attempts += 1;
            Err(std::io::ErrorKind::DirectoryNotEmpty.into())
        },
    )
    .unwrap();

    assert_eq!(attempts, git_engine::staged_directory_removal::MAX_STAGED_DELETE_ATTEMPTS);
    assert!(root.is_dir());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(result.unrecovered_staged_paths, vec![root.to_str().unwrap()]);
    assert_eq!(
        result.staged_path_outcomes,
        vec![git_engine::StagedPathOutcome {
            path: root.to_str().unwrap().to_owned(),
            status: git_engine::StagedPathStatus::RequiresAttention,
            reason: None,
        }]
    );
}

#[test]
fn prune_reports_only_owned_children_of_a_legacy_staging_root() {
    let fixture = build_fixture("prune-legacy-unrecorded-root");
    let foreign = build_fixture("prune-legacy-foreign-root");
    let root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&root).unwrap();
    let owned = root.join(format!("{CHECKOUT_STAGING_PREFIX}owned"));
    let foreign_child = root.join(format!("{CHECKOUT_STAGING_PREFIX}foreign"));
    let unowned_child = root.join(format!("{CHECKOUT_STAGING_PREFIX}unowned"));
    std::fs::create_dir(&owned).unwrap();
    std::fs::create_dir(&foreign_child).unwrap();
    std::fs::create_dir(&unowned_child).unwrap();
    std::fs::write(
        owned.join(REMOVAL_REPOSITORY_IDENTITY_FILE),
        fixture.repo.commondir().canonicalize().unwrap().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(
        foreign_child.join(REMOVAL_REPOSITORY_IDENTITY_FILE),
        foreign.repo.commondir().canonicalize().unwrap().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let untouched = root.join("keep");
    std::fs::write(&untouched, b"unrecorded").unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(std::fs::read(&untouched).unwrap(), b"unrecorded");
    assert!(foreign_child.is_dir());
    assert!(unowned_child.is_dir());
    assert!(owned.is_dir());
    assert_eq!(result.unrecovered_staged_paths, vec![owned.to_str().unwrap()]);
    assert_eq!(
        result.staged_path_outcomes,
        vec![git_engine::StagedPathOutcome {
            path: owned.to_str().unwrap().to_owned(),
            status: git_engine::StagedPathStatus::RequiresAttention,
            reason: None,
        }]
    );
}

#[test]
fn prune_finishes_a_recorded_orphan_with_finder_metadata() {
    let fixture = build_fixture("prune-recorded-orphan-finder");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        git_engine::remove_worktree_with(repo_path(&fixture), &added.worktree.path, 0, |_| {
            panic!("interrupt after recording and staging");
        })
    }));
    assert!(interrupted.is_err());
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    let markers = std::fs::read_dir(&recovery).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(markers.len(), 1);
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(markers[0].path()).unwrap()).unwrap();
    let staged = PathBuf::from(record["staging"].as_str().unwrap());
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"finder").unwrap();
    let stranded = staged.join("stranded");
    std::fs::create_dir(&stranded).unwrap();
    std::fs::write(stranded.join("artifact"), b"orphan").unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.staged_path_outcomes.len(), 1);
    assert_eq!(result.staged_path_outcomes[0].path, staged.to_str().unwrap());
    assert_eq!(result.staged_path_outcomes[0].status, git_engine::StagedPathStatus::Completed);
    assert!(!staged.exists());
    assert!(!stranded.exists());
    assert!(!recovery.exists());
    assert!(!Path::new(&added.worktree.path).exists());
    assert!(!fixture.path.join(REMOVAL_STAGING_DIRECTORY).exists());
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
fn prune_staging_refuses_same_token_replacement_after_validation() {
    use std::os::unix::fs::MetadataExt;

    let fixture = build_fixture("prune-staging-same-token-replacement");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}replaced"));
    let displaced = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}displaced"));
    std::fs::create_dir(&staged).unwrap();
    let token = staged.file_name().unwrap().as_encoded_bytes();
    std::fs::write(staged.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    let validated = std::fs::symlink_metadata(&staged).unwrap();
    std::fs::rename(&staged, &displaced).unwrap();
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(staged.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"replacement").unwrap();

    let recovered = git_engine::staged_directory_removal::remove_staged_directory_without_checkout(
        &staged,
        Some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
        (validated.dev(), validated.ino()),
    )
    .unwrap();

    assert!(!recovered);
    assert_eq!(std::fs::read(staged.join(REMOVAL_PROVENANCE_FILE)).unwrap(), token);
    assert_eq!(std::fs::read(staged.join(MACOS_FINDER_FILE)).unwrap(), b"replacement");
    assert!(displaced.join(REMOVAL_PROVENANCE_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn prune_staging_refuses_replacement_with_allowed_names_but_wrong_provenance() {
    use std::os::unix::fs::MetadataExt;

    let fixture = build_fixture("prune-staging-replacement-provenance");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}replacement"));
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(staged.join(REMOVAL_PROVENANCE_FILE), b"different-stage").unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"finder").unwrap();

    let metadata = std::fs::symlink_metadata(&staged).unwrap();
    let recovered = git_engine::staged_directory_removal::remove_staged_directory_without_checkout(
        &staged,
        Some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
        (metadata.dev(), metadata.ino()),
    )
    .unwrap();

    assert!(!recovered);
    assert_eq!(std::fs::read(staged.join(REMOVAL_PROVENANCE_FILE)).unwrap(), b"different-stage");
    assert_eq!(std::fs::read(staged.join(MACOS_FINDER_FILE)).unwrap(), b"finder");
}

#[cfg(unix)]
#[test]
fn prune_recorded_staging_removes_matching_directory_identity() {
    use std::os::unix::fs::MetadataExt;

    let fixture = build_fixture("prune-recorded-staging-matching-identity");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}recorded"));
    std::fs::create_dir(&staged).unwrap();
    let metadata = std::fs::symlink_metadata(&staged).unwrap();

    let recovered = git_engine::staged_directory_removal::remove_staged_directory_without_checkout(
        &staged,
        None,
        MACOS_FINDER_FILE,
        (metadata.dev(), metadata.ino()),
    )
    .unwrap();

    assert!(recovered);
    assert!(!staged.exists());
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
fn prune_staging_without_checkout_preserves_directory_added_after_validation() {
    let fixture = build_fixture("prune-staging-concurrent-checkout");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}concurrent"));
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(
        staged.join(REMOVAL_PROVENANCE_FILE),
        staged.file_name().unwrap().as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"finder").unwrap();
    let added_checkout = staged.join(STAGED_CHECKOUT_DIRECTORY);
    let recovered =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_with(
            &staged,
            Some(REMOVAL_PROVENANCE_FILE),
            MACOS_FINDER_FILE,
            |path, identity| record_test_quarantine(&fixture.path, path, identity),
            |directory, name| {
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())?;
                if name == std::ffi::OsStr::new(MACOS_FINDER_FILE) {
                    std::fs::create_dir(&added_checkout)?;
                    std::fs::write(added_checkout.join("keep"), b"unrelated")?;
                }
                Ok(())
            },
            |parent, name| {
                rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                    .map_err(std::io::Error::from)
            },
        )
        .unwrap();

    assert!(!recovered);
    assert!(added_checkout.join("keep").is_file());
    assert!(staged.is_dir());
    assert_eq!(
        std::fs::read(staged.join(REMOVAL_PROVENANCE_FILE)).unwrap(),
        staged.file_name().unwrap().as_encoded_bytes()
    );
    std::fs::remove_dir_all(&added_checkout).unwrap();
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(&staged).unwrap();
    assert!(
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout(
            &staged,
            Some(REMOVAL_PROVENANCE_FILE),
            MACOS_FINDER_FILE,
            (metadata.dev(), metadata.ino()),
        )
        .unwrap()
    );
    assert!(!staged.exists());
}

#[cfg(unix)]
#[test]
fn prune_staging_preserves_sidecar_replaced_after_type_check() {
    let fixture = build_fixture("prune-staging-sidecar-replacement");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}sidecar-replacement"));
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(
        staged.join(REMOVAL_PROVENANCE_FILE),
        staged.file_name().unwrap().as_encoded_bytes(),
    )
    .unwrap();
    let sidecar = staged.join(MACOS_FINDER_FILE);
    std::fs::write(&sidecar, b"original").unwrap();
    let mut replaced = false;

    let recovered =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_with(
            &staged,
            Some(REMOVAL_PROVENANCE_FILE),
            MACOS_FINDER_FILE,
            |path, identity| record_test_quarantine(&fixture.path, path, identity),
            |directory, name| {
                if name == std::ffi::OsStr::new(MACOS_FINDER_FILE) {
                    if sidecar.exists() {
                        std::fs::remove_file(&sidecar)?;
                    }
                    std::fs::write(&sidecar, b"replacement")?;
                    replaced = true;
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

    assert!(replaced);
    assert!(!recovered);
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"replacement");
    assert!(staged.join(REMOVAL_PROVENANCE_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn prune_staging_without_checkout_does_not_delete_symlink_replacement_target() {
    let fixture = build_fixture("prune-staging-symlink-swap");
    let staged = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}swapped"));
    let moved = fixture.path.join(format!("{CHECKOUT_STAGING_PREFIX}moved"));
    let victim = fixture.path.join("victim");
    std::fs::create_dir(&staged).unwrap();
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(
        staged.join(REMOVAL_PROVENANCE_FILE),
        staged.file_name().unwrap().as_encoded_bytes(),
    )
    .unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"finder").unwrap();
    std::fs::write(victim.join(REMOVAL_PROVENANCE_FILE), b"provenance").unwrap();
    std::fs::write(victim.join(MACOS_FINDER_FILE), b"finder").unwrap();

    let mut swapped = false;
    let recovered =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_with(
            &staged,
            Some(REMOVAL_PROVENANCE_FILE),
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
    assert_eq!(std::fs::read(victim.join(REMOVAL_PROVENANCE_FILE)).unwrap(), b"provenance");
    assert_eq!(std::fs::read(victim.join(MACOS_FINDER_FILE)).unwrap(), b"finder");
    assert!(moved.join(REMOVAL_PROVENANCE_FILE).exists());
    assert!(!moved.join(MACOS_FINDER_FILE).exists());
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
#[test]
fn prune_lists_legacy_staging_without_deleting_it_or_a_forged_marker_target() {
    const REMOVAL_PROVENANCE_TOKEN: &str = "0123456789abcdef0123456789abcdef";
    let root = tempfile::tempdir().unwrap();
    let fixture = build_fixture_at(root.path().join("repository"));
    let staged = fixture
        .path
        .parent()
        .unwrap()
        .join(format!("{CHECKOUT_STAGING_PREFIX}legacy-{}", process::id()));
    std::fs::create_dir(&staged).unwrap();
    std::fs::write(staged.join(MACOS_FINDER_FILE), b"finder").unwrap();
    assert_eq!(std::fs::read_dir(&staged).unwrap().count(), 1);
    let empty = fixture
        .path
        .parent()
        .unwrap()
        .join(format!("{CHECKOUT_STAGING_PREFIX}empty-{}", process::id()));
    std::fs::create_dir(&empty).unwrap();
    let admin_staged = fixture.repo.commondir().join(format!("{ADMIN_STAGING_PREFIX}unmarked"));
    std::fs::create_dir(&admin_staged).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let forged_dir = outside
        .path()
        .join(REMOVAL_STAGING_DIRECTORY)
        .join(format!("{CHECKOUT_STAGING_PREFIX}forged"));
    let forged = forged_dir.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::create_dir_all(&forged).unwrap();
    std::fs::write(forged.join("keep"), b"unrelated").unwrap();
    std::fs::write(forged_dir.join(REMOVAL_PROVENANCE_FILE), REMOVAL_PROVENANCE_TOKEN).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(forged_dir.file_name().unwrap());
    std::fs::write(
        &marker,
        format!(
            "{}\n{REMOVAL_PROVENANCE_TOKEN}\n{}",
            forged.display(),
            fixture.repo.commondir().display()
        ),
    )
    .unwrap();

    let pruned = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(pruned.pruned_registrations.is_empty());
    let mut expected = vec![
        marker.to_string_lossy().into_owned(),
        admin_staged.to_string_lossy().into_owned(),
        empty.to_string_lossy().into_owned(),
        staged.to_string_lossy().into_owned(),
    ];
    expected.sort();
    assert_eq!(pruned.unrecovered_staged_paths, expected);
    assert!(staged.exists());
    assert!(empty.exists());
    assert!(admin_staged.exists());
    assert!(forged.join("keep").exists());
    assert!(marker.exists());
}

#[test]
fn prune_does_not_list_sibling_repository_staging() {
    let root = tempfile::tempdir().unwrap();
    let first = build_fixture_at(root.path().join("first"));
    let second = build_fixture_at(root.path().join("second"));
    let staging_root = root.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::write(
        stage.join(REMOVAL_REPOSITORY_IDENTITY_FILE),
        second.repo.commondir().canonicalize().unwrap().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let recovery = second.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": second.repo.commondir().canonicalize().unwrap(),
            "original_checkout": root.path().join("removed"),
            "admin": second.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join("removed"),
            "staging_directory": stage,
            "token": token,
        }))
        .unwrap(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&first)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(stage.is_dir());
    assert!(marker.is_file());
}

#[cfg(unix)]
#[test]
fn prune_does_not_list_sibling_repository_quarantine_or_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let first = build_fixture_at(root.path().join("first"));
    let second = build_fixture_at(root.path().join("second"));
    let staging_root = root.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let cleanup = tempfile::Builder::new()
        .prefix(git_engine::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let staged_identity = std::fs::metadata(&stage).unwrap();
    let quarantine_identity = std::fs::metadata(&quarantine).unwrap();
    let cleanup_identity = std::fs::metadata(&cleanup).unwrap();
    let recovery = second.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    std::fs::write(
        recovery.join(token),
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": second.repo.commondir().canonicalize().unwrap(),
            "original_checkout": root.path().join("removed"),
            "admin": second.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join("removed"),
            "staging_directory": stage,
            "token": token,
            "quarantine": {
                "path": quarantine,
                "staging_device": staged_identity.dev(),
                "staging_inode": staged_identity.ino(),
                "quarantine_device": quarantine_identity.dev(),
                "quarantine_inode": quarantine_identity.ino(),
                "holder": {
                    "path": cleanup,
                    "identity": [cleanup_identity.dev(), cleanup_identity.ino()],
                },
            },
        }))
        .unwrap(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&first)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(stage.is_dir());
    assert!(quarantine.is_dir());
    assert!(cleanup.is_dir());
}

#[test]
fn prune_lists_owned_staging_with_provenance_before_recovery_marker() {
    let root = tempfile::tempdir().unwrap();
    let fixture = build_fixture_at(root.path().join("repository"));
    let staging_root = root.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::write(
        stage.join(REMOVAL_REPOSITORY_IDENTITY_FILE),
        fixture.repo.commondir().canonicalize().unwrap().as_os_str().as_encoded_bytes(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.unrecovered_staged_paths, vec![stage.to_str().unwrap().to_owned()]);
    assert!(stage.is_dir());
    assert!(!fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY).exists());
}

#[cfg(unix)]
#[test]
fn prune_reports_unrecorded_staging_files_and_symlinks_without_following_them() {
    let fixture = build_fixture("prune-unrecorded-staging-entry-types");
    let staging_root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).expect("checkout staging root must be created");
    let outside = tempfile::tempdir().expect("outside directory must be created");
    let kept = outside.path().join("keep");
    std::fs::write(&kept, b"unrelated").expect("outside file must be written");
    let mut expected = Vec::new();
    let mut unowned = Vec::new();
    for (root, prefix) in [
        (fixture.repo.commondir().to_path_buf(), ADMIN_STAGING_PREFIX),
        (fixture.path.clone(), CHECKOUT_STAGING_PREFIX),
        (staging_root.clone(), CHECKOUT_STAGING_PREFIX),
    ] {
        let file = root.join(format!("{prefix}file"));
        let link = root.join(format!("{prefix}link"));
        std::fs::write(&file, b"unrelated").expect("staging file must be written");
        std::os::unix::fs::symlink(outside.path(), &link).expect("staging link must be created");
        if root != staging_root {
            expected.push(file.to_str().unwrap().to_owned());
            expected.push(link.to_str().unwrap().to_owned());
        } else {
            unowned.push(file.to_str().unwrap().to_owned());
            unowned.push(link.to_str().unwrap().to_owned());
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"unrelated");
        assert_eq!(std::fs::read_link(&link).unwrap(), outside.path());
    }
    expected.sort();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    let reported = result
        .unrecovered_staged_paths
        .iter()
        .filter(|path| expected.contains(path))
        .collect::<Vec<_>>();
    assert!(!expected.is_empty());
    assert_eq!(reported.len(), EXPECTED_UNRECOVERED_NON_DIRECTORY_STAGING_ENTRIES);
    assert_eq!(reported, expected.iter().collect::<Vec<_>>());
    assert!(!unowned.is_empty());
    assert!(unowned.iter().all(|path| !result.unrecovered_staged_paths.contains(path)));
    assert!(result.recovered_staged_paths.is_empty());
    assert_eq!(std::fs::read(&kept).unwrap(), b"unrelated");
    for path in &expected {
        assert!(std::fs::symlink_metadata(path).is_ok());
    }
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
fn prune_retries_finder_file_added_after_setup_scan() {
    let fixture = build_fixture("removal-setup-late-finder");
    let removal = recorded_removal(&fixture);
    let common = fixture.repo.commondir().canonicalize().expect("common Git directory");
    let token = removal.staging.file_name().expect("stage token").to_str().expect("UTF-8 token");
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
    let mut stage_calls = 0;

    let result = git_engine::prune_worktrees_with(repo_path(&fixture), |path| {
        if path == removal.staging.as_path() {
            stage_calls += 1;
            if stage_calls == 2 {
                std::fs::write(path.join(MACOS_FINDER_FILE), b"late Finder metadata")?;
            }
        }
        Ok(())
    })
    .expect("setup replay must retry");

    assert!(stage_calls >= 2);
    assert!(!result.recovered_staged_paths.is_empty());
    assert!(
        result.recovered_staged_paths.contains(&removal.staging.to_string_lossy().into_owned())
    );
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!removal.marker.exists());
    assert!(!removal.staging.exists());
    assert!(removal.checkout.is_dir());
    assert!(removal.admin.is_dir());
}

#[cfg(unix)]
#[test]
fn prune_setup_finder_race_exhaustion_retains_record() {
    let fixture = build_fixture("removal-setup-repeated-finder");
    let removal = recorded_removal(&fixture);
    let common = fixture.repo.commondir().canonicalize().expect("common Git directory");
    let token = removal.staging.file_name().expect("stage token").to_str().expect("UTF-8 token");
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
    let mut stage_calls = 0;

    let result = git_engine::prune_worktrees_with(repo_path(&fixture), |path| {
        if path == removal.staging.as_path() {
            stage_calls += 1;
            if stage_calls >= 2 {
                std::fs::write(path.join(MACOS_FINDER_FILE), b"repeated Finder metadata")?;
            }
        }
        Ok(())
    })
    .expect("repeated arrivals are reported per path");

    assert!(stage_calls >= 2);
    assert!(
        result.unrecovered_staged_paths.contains(&removal.marker.to_string_lossy().into_owned())
    );
    assert!(
        result.unrecovered_staged_paths.contains(&removal.staging.to_string_lossy().into_owned())
    );
    assert!(
        result
            .staged_path_outcomes
            .iter()
            .any(|outcome| outcome.path == removal.staging.to_string_lossy()
                && outcome.status == git_engine::StagedPathStatus::RequiresAttention)
    );
    assert!(removal.marker.exists());
    assert!(removal.staging.join(MACOS_FINDER_FILE).exists());
    assert!(removal.checkout.is_dir());
    assert!(removal.admin.is_dir());
}

#[test]
fn removal_setup_record_is_published_before_stage_creation() {
    let source = include_str!("../src/worktrees.rs");
    let setup = source
        .split_once("let setup = RemovalProvenance {")
        .expect("durable setup record")
        .1
        .split_once("let record = RemovalRecord {")
        .expect("full removal record")
        .0;
    let marker =
        setup.find("let record_path = write_removal_record(").expect("initial marker publication");
    let stage = setup.find("std::fs::create_dir(&staging)").expect("stage creation");
    assert!(marker < stage);
    let writer = source
        .split_once("fn write_removal_record(")
        .expect("removal record writer")
        .1
        .split_once("fn replace_removal_record(")
        .expect("replacement writer")
        .0;
    assert!(writer.contains("crate::atomic_write::publish(&path, &bytes, true)"));
    let replacement = source
        .split_once("fn replace_removal_record(")
        .expect("replacement writer")
        .1
        .split_once("fn write_staging_provenance_token(")
        .expect("provenance writer")
        .0;
    assert!(replacement.contains("crate::atomic_write::publish(path, &bytes, false)"));
}

#[cfg(unix)]
#[test]
fn prune_recovers_quarantine_created_before_snapshot_identity_publication() {
    use std::os::unix::fs::MetadataExt;

    let fixture = build_fixture("pending-snapshot-quarantine");
    let removal = recorded_removal(&fixture);
    let stage_metadata = std::fs::metadata(&removal.staging).expect("staging identity");
    let quarantine =
        removal.staging.parent().expect("staging parent").join(TEST_PENDING_QUARANTINE_NAME);
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&removal.marker).expect("removal marker"))
            .expect("parse removal marker");
    record["quarantine"] = serde_json::json!({
        "path": quarantine,
        "staging_device": stage_metadata.dev(),
        "staging_inode": stage_metadata.ino(),
        "quarantine_device": 0,
        "quarantine_inode": 0,
        "snapshot_tree": true,
    });
    std::fs::write(&removal.marker, serde_json::to_vec(&record).expect("marker bytes"))
        .expect("publish pending record");
    std::fs::File::open(&removal.marker).expect("marker file").sync_all().expect("sync marker");
    std::fs::File::open(removal.marker.parent().expect("recovery directory"))
        .expect("recovery directory")
        .sync_all()
        .expect("sync recovery directory");
    std::fs::create_dir(&quarantine).expect("quarantine created before crash");
    std::fs::write(quarantine.join(MACOS_FINDER_FILE), b"finder").expect("Finder metadata");

    let result =
        git_engine::prune_worktrees(repo_path(&fixture)).expect("replay pending quarantine");

    assert!(result.unrecovered_staged_paths.is_empty());
    let expected = [
        removal.staging.to_string_lossy().into_owned(),
        removal.staging.parent().expect("staging parent").to_string_lossy().into_owned(),
    ];
    assert_eq!(result.staged_path_outcomes.len(), expected.len());
    for path in expected {
        assert!(result.staged_path_outcomes.iter().any(|outcome| {
            outcome.path == path && outcome.status == git_engine::StagedPathStatus::Completed
        }));
    }
    assert!(!quarantine.exists());
    assert!(!removal.staging.exists());
    assert!(!removal.marker.exists());
}

#[cfg(unix)]
#[test]
fn pending_stage_token_quarantine_replay_preserves_staged_directory() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("stage");
    std::fs::create_dir(&staged).expect("staged directory");
    std::fs::write(staged.join("keep"), b"kept").expect("staged content");
    let metadata = std::fs::metadata(&staged).expect("staged identity");
    let quarantine = root.path().join(TEST_PENDING_QUARANTINE_NAME);
    std::fs::create_dir(&quarantine).expect("quarantine created before crash");
    std::fs::write(quarantine.join(QUARANTINE_STAGE_TOKEN_FILE), b"sta")
        .expect("partial stage token");
    let result = git_engine::staged_directory_removal::reconcile_pending_quarantine(
        &staged,
        &quarantine,
        (metadata.dev(), metadata.ino()),
        true,
    )
    .expect("reconcile pending quarantine");

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Staged
    ));
    assert!(!quarantine.exists());
    assert_eq!(std::fs::read(staged.join("keep")).expect("staged content"), b"kept");
}

#[cfg(unix)]
#[test]
fn prune_finishes_recorded_staging_contents_before_checkout_rename() {
    let fixture = build_fixture("recorded-removal-before-extra");
    let removal = recorded_removal(&fixture);
    let unrelated = removal.staging.join("unrelated");
    std::fs::create_dir(&unrelated).expect("unrelated directory must be created");
    std::fs::write(unrelated.join("keep"), b"unrelated").expect("unrelated file must be written");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    let expected = [
        removal.staging.to_str().unwrap().to_owned(),
        removal.staging.parent().unwrap().to_str().unwrap().to_owned(),
    ];
    assert_eq!(result.recovered_staged_paths, vec![expected[0].clone()]);
    assert_eq!(result.staged_path_outcomes.len(), expected.len());
    for path in expected {
        assert!(result.staged_path_outcomes.iter().any(|outcome| {
            outcome.path == path && outcome.status == git_engine::StagedPathStatus::Completed
        }));
    }
    assert!(!unrelated.exists());
    assert!(!removal.marker.exists());
    assert!(removal.checkout.exists());
    assert!(removal.admin.exists());
}

#[cfg(unix)]
#[test]
fn prune_finishes_recorded_staging_contents_after_checkout_rename_or_deletion() {
    let crash_points = [false, true];
    assert_eq!(crash_points.len(), 2);
    for checkout_deleted in crash_points {
        let fixture = build_fixture(&format!("recorded-removal-after-extra-{checkout_deleted}"));
        let removal = recorded_removal(&fixture);
        let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
        std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
        if checkout_deleted {
            std::fs::remove_dir_all(&staged).expect("checkout must be deleted");
        }
        let unrelated = removal.staging.join("unrelated");
        std::fs::create_dir(&unrelated).expect("unrelated directory must be created");
        std::fs::write(unrelated.join("keep"), b"unrelated")
            .expect("unrelated file must be written");

        let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

        let expected = [
            removal.staging.to_str().unwrap().to_owned(),
            removal.staging.parent().unwrap().to_str().unwrap().to_owned(),
        ];
        assert_eq!(result.recovered_staged_paths, vec![expected[0].clone()]);
        assert_eq!(result.staged_path_outcomes.len(), expected.len());
        for path in expected {
            assert!(result.staged_path_outcomes.iter().any(|outcome| {
                outcome.path == path && outcome.status == git_engine::StagedPathStatus::Completed
            }));
        }
        assert!(!unrelated.exists());
        assert!(!removal.marker.exists());
        assert!(!staged.exists());
        assert!(!removal.checkout.exists());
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
fn prune_recovers_provenance_and_reports_sibling_staging_outside_remaining_worktree_parents() {
    let fixture = build_fixture("provenance-removal-outside-parent");
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
    let token = removal.staging.file_name().unwrap().to_str().unwrap();
    std::fs::write(removal.staging.join(REMOVAL_PROVENANCE_FILE), token)
        .expect("staging provenance must be written");
    let provenance = serde_json::json!({
        "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
        "original_checkout": removal.checkout,
        "admin": removal.admin,
        "staging_directory": removal.staging,
        "token": token,
    });
    std::fs::write(&removal.marker, serde_json::to_vec(&provenance).unwrap())
        .expect("provenance marker must be written");
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    std::fs::remove_dir_all(&removal.admin).expect("admin must be deleted");
    assert_eq!(
        fixture.repo.worktrees().expect("worktree names must load").len(),
        EXPECTED_WORKTREE_COUNT_WITHOUT_ADMIN
    );
    let sibling = outside.path().join(format!("{CHECKOUT_STAGING_PREFIX}sibling"));
    std::fs::write(&sibling, b"unrelated").expect("sibling staging must be written");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");

    assert_eq!(result.recovered_staged_paths, vec![removal.staging.to_str().unwrap().to_owned()]);
    assert_eq!(result.unrecovered_staged_paths, vec![sibling.to_str().unwrap().to_owned()]);
    assert!(!removal.marker.exists());
    assert!(!removal.staging.exists());
    assert!(sibling.exists());
}

#[cfg(unix)]
#[test]
fn prune_recovers_admin_record_and_reports_sibling_staging_outside_remaining_worktree_parents() {
    let fixture = build_fixture("recorded-admin-outside-parent");
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
    std::fs::remove_dir_all(&removal.checkout).expect("checkout must be deleted");
    std::fs::remove_file(&removal.marker).expect("checkout marker must be deleted");
    std::fs::remove_dir(&removal.staging).expect("empty staging must be deleted");
    let marker = removal.marker.parent().unwrap().join(removal.staged_admin.file_name().unwrap());
    let record = serde_json::json!({
        "version": REMOVAL_RECORD_VERSION,
        "checkout": removal.checkout,
        "admin": removal.admin,
        "staged_admin": removal.staged_admin,
        "admin_identity": removal_identity(&removal.admin),
    });
    std::fs::write(&marker, serde_json::to_vec(&record).unwrap())
        .expect("admin record must be written");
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

    assert_eq!(
        result.recovered_staged_paths,
        vec![removal.staged_admin.to_str().unwrap().to_owned()]
    );
    assert_eq!(
        result.unrecovered_staged_paths,
        vec![sibling_file.to_str().unwrap().to_owned(), sibling_link.to_str().unwrap().to_owned()]
    );
    assert!(!marker.exists());
    assert!(!removal.staged_admin.exists());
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
fn prune_recovers_recorded_staging_with_finder_file_after_checkout_deletion() {
    let fixture = build_fixture("recorded-removal-finder-file");
    let removal = recorded_removal(&fixture);
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    std::fs::rename(&removal.admin, &removal.staged_admin).expect("admin must be staged");
    std::fs::remove_dir_all(&staged).expect("staged checkout must be deleted");
    std::fs::write(removal.staging.join(MACOS_FINDER_FILE), b"finder")
        .expect("Finder file must be written");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");

    assert_eq!(result.recovered_staged_paths, vec![removal.staging.to_str().unwrap().to_owned()]);
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!removal.marker.exists());
    assert!(!removal.staging.exists());
    assert!(!removal.staged_admin.exists());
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
fn prune_replays_recorded_admin_removal_before_and_after_admin_rename() {
    let crash_points = [false, true];
    assert_eq!(crash_points.len(), 2);
    for admin_staged in crash_points {
        let fixture = build_fixture(&format!("recorded-admin-{admin_staged}"));
        let removal = recorded_removal(&fixture);
        std::fs::remove_dir_all(&removal.checkout).expect("checkout must be removed");
        std::fs::remove_file(&removal.marker).expect("checkout record must be removed");
        std::fs::remove_dir(&removal.staging).expect("empty staging must be removed");
        let marker = fixture
            .repo
            .commondir()
            .join(REMOVAL_RECOVERY_DIRECTORY)
            .join(removal.staged_admin.file_name().unwrap());
        let record = serde_json::json!({
            "version": REMOVAL_RECORD_VERSION,
            "checkout": removal.checkout,
            "admin": removal.admin,
            "staged_admin": removal.staged_admin,
            "admin_identity": removal_identity(&removal.admin),
        });
        std::fs::write(&marker, serde_json::to_vec(&record).unwrap())
            .expect("admin record must be written");
        if admin_staged {
            std::fs::rename(&removal.admin, &removal.staged_admin).expect("admin must be staged");
        }

        let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must recover");

        assert_eq!(
            result.recovered_staged_paths,
            vec![removal.staged_admin.to_str().unwrap().to_owned()]
        );
        assert!(result.unrecovered_staged_paths.is_empty());
        assert!(!marker.exists());
        assert!(!removal.admin.exists());
        assert!(!removal.staged_admin.exists());
    }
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
fn prune_refuses_registration_only_replay_with_admin_modules() {
    let fixture = build_fixture("registration-only-replay-modules");
    let outside = tempfile::tempdir().unwrap();
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
    std::fs::remove_file(&removal.marker).unwrap();
    std::fs::remove_dir(&removal.staging).unwrap();
    let marker = removal.marker.parent().unwrap().join(removal.staged_admin.file_name().unwrap());
    let record = serde_json::json!({
        "version": REMOVAL_RECORD_VERSION,
        "checkout": removal.checkout,
        "admin": removal.admin,
        "staged_admin": removal.staged_admin,
        "admin_identity": removal_identity(&removal.admin),
        "registration_only": true,
    });
    std::fs::write(&marker, serde_json::to_vec(&record).unwrap()).unwrap();
    let module_file = removal.admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE);
    std::fs::create_dir_all(module_file.parent().unwrap()).unwrap();
    std::fs::write(&module_file, b"retained module object").unwrap();
    let retained_checkout = outside.path().join("retained-checkout");
    std::fs::rename(&removal.checkout, &retained_checkout).unwrap();

    let error = git_engine::prune_worktrees(repo_path(&fixture)).unwrap_err();

    assert!(matches!(error, Error::Worktree { operation: "prune", detail }
        if detail.contains("nested repository")));
    assert_eq!(std::fs::read(&module_file).unwrap(), b"retained module object");
    assert!(removal.admin.is_dir());
    assert!(marker.is_file());
    std::fs::rename(&retained_checkout, &removal.checkout).unwrap();
    assert!(removal.checkout.is_dir());
}

#[cfg(unix)]
#[test]
fn prune_reports_a_symlinked_recovery_directory_without_reading_its_markers() {
    let fixture = build_fixture("symlinked-removal-recovery");
    let outside = tempfile::tempdir().expect("outside directory must be created");
    let marker = outside.path().join(format!("{CHECKOUT_STAGING_PREFIX}forged"));
    std::fs::write(&marker, b"forged").expect("outside marker must be written");
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::os::unix::fs::symlink(outside.path(), &recovery)
        .expect("recovery symlink must be created");

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must report");

    assert_eq!(result.unrecovered_staged_paths, vec![recovery.to_str().unwrap().to_owned()]);
    assert!(result.recovered_staged_paths.is_empty());
    assert!(marker.exists());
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

#[test]
fn prune_removes_validated_staging_parent_and_marker_after_checkout_disappears() {
    let fixture = build_fixture("prune-finished-staged-delete");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree created");
    let checkout = Path::new(&added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::write(stage.join(MACOS_FINDER_FILE), b"finder").unwrap();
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
    std::fs::remove_dir_all(checkout).unwrap();
    assert!(stage.is_dir());
    assert!(marker.is_file());

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.pruned_registrations.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    assert!(!stage.exists());
    assert!(!marker.exists());
    assert!(!recovery.exists());
}

#[cfg(unix)]
#[test]
fn prune_removes_validated_staged_checkout_snapshot() {
    let fixture = build_fixture("prune-validated-staged-checkout");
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
    assert!(staged_checkout.join(GITLINK_FILE).is_file());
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
    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.pruned_registrations.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!stage.exists());
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn provenance_checkout_retry_exhaustion_requires_attention_with_path() {
    let fixture = build_fixture("provenance-retry-exhaustion");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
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
    let mut attempts = 0;
    let result = git_engine::prune_worktrees_with(repo_path(&fixture), |path| {
        if path == staged_checkout {
            attempts += 1;
            return Err(std::io::ErrorKind::DirectoryNotEmpty.into());
        }
        Ok(())
    })
    .expect("retry exhaustion is reported per path");

    assert!(attempts > 1);
    assert!(result.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(result.unrecovered_staged_paths.contains(&stage.to_string_lossy().into_owned()));
    assert!(
        result.staged_path_outcomes.iter().any(|outcome| outcome.path == stage.to_string_lossy()
            && outcome.status == git_engine::StagedPathStatus::RequiresAttention)
    );
    assert!(staged_checkout.is_dir());
    assert!(marker.is_file());
}

#[cfg(unix)]
#[test]
fn prune_keeps_marker_when_recorded_quarantine_has_no_staged_provenance() {
    let fixture = build_fixture_at(tempfile::tempdir().unwrap().keep());
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::remove_dir_all(&checkout).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let mut recorded_path = None;
    let mut pending_seen = false;
    let interrupted =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_recorded_with(
            &stage,
            REMOVAL_PROVENANCE_FILE,
            MACOS_FINDER_FILE,
            |quarantine, identity| {
                assert!(stage.is_dir());
                if identity.quarantine
                    == git_engine::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
                {
                    pending_seen = true;
                    assert!(!quarantine.exists());
                } else {
                    assert_eq!(
                        std::fs::read(quarantine.join(QUARANTINE_STAGE_TOKEN_FILE))?,
                        token.as_bytes()
                    );
                }
                let record = serde_json::to_vec(&serde_json::json!({
                    "repository_identity": fixture.repo.commondir().canonicalize()?,
                    "original_checkout": checkout,
                    "admin": admin,
                    "staging_directory": stage,
                    "token": token,
                    "quarantine": {
                        "path": quarantine,
                        "staging_device": identity.staged.0,
                        "staging_inode": identity.staged.1,
                        "quarantine_device": identity.quarantine.0,
                        "quarantine_inode": identity.quarantine.1,
                        "stage_token_identity": identity.stage_token,
                        "sidecar_identity": identity.sidecar,
                    },
                }))
                .map_err(std::io::Error::other)?;
                std::fs::write(&marker, record)?;
                std::fs::File::open(&marker)?.sync_all()?;
                recorded_path = Some(quarantine.to_path_buf());
                Ok(())
            },
            |directory, name| {
                if name == std::ffi::OsStr::new(REMOVAL_PROVENANCE_FILE) {
                    Err(std::io::ErrorKind::Interrupted.into())
                } else {
                    rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())
                        .map_err(std::io::Error::from)
                }
            },
            |directory, name| {
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::REMOVEDIR)
                    .map_err(std::io::Error::from)
            },
        );
    assert!(interrupted.is_err());
    assert!(pending_seen);
    let quarantine = recorded_path.unwrap();
    assert!(!stage.exists());
    assert!(quarantine.join(REMOVAL_PROVENANCE_FILE).is_file());
    let unexpected = quarantine.join("unexpected");
    std::fs::write(&unexpected, b"keep").unwrap();
    let late_sidecar = quarantine.join(MACOS_FINDER_FILE);
    std::fs::write(&late_sidecar, b"late sidecar").unwrap();

    let blocked = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();
    assert!(blocked.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(blocked.unrecovered_staged_paths.contains(&quarantine.to_string_lossy().into_owned()));
    assert!(marker.is_file());
    assert_eq!(std::fs::read(&unexpected).unwrap(), b"keep");
    assert_eq!(std::fs::read(&late_sidecar).unwrap(), b"late sidecar");

    std::fs::remove_file(unexpected).unwrap();
    let unrecovered = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();
    assert!(unrecovered.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(
        unrecovered.unrecovered_staged_paths.contains(&quarantine.to_string_lossy().into_owned())
    );
    assert!(marker.is_file());
    assert!(quarantine.join(REMOVAL_PROVENANCE_FILE).is_file());
    assert_eq!(std::fs::read(&late_sidecar).unwrap(), b"late sidecar");
}

#[cfg(unix)]
#[test]
fn prune_clears_marker_after_recorded_quarantine_was_deleted() {
    let parent = tempfile::tempdir().unwrap();
    let fixture = build_fixture_at(parent.path().join("repo"));
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    std::fs::remove_dir_all(&checkout).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let mut quarantine_path = None;
    let removed =
        git_engine::staged_directory_removal::remove_staged_directory_without_checkout_recorded_with(
            &stage,
            REMOVAL_PROVENANCE_FILE,
            MACOS_FINDER_FILE,
            |quarantine, identity| {
                quarantine_path = Some(quarantine.to_path_buf());
                std::fs::write(
                    &marker,
                    serde_json::to_vec(&serde_json::json!({
                        "repository_identity": fixture.repo.commondir().canonicalize()?,
                        "original_checkout": checkout,
                        "admin": admin,
                        "staging_directory": stage,
                        "token": token,
                        "quarantine": {
                            "path": quarantine,
                            "staging_device": identity.staged.0,
                            "staging_inode": identity.staged.1,
                            "quarantine_device": identity.quarantine.0,
                            "quarantine_inode": identity.quarantine.1,
                            "stage_token_identity": identity.stage_token,
                            "sidecar_identity": identity.sidecar,
                        },
                    }))
                    .map_err(std::io::Error::other)?,
                )
            },
            |directory, name| {
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())
                    .map_err(std::io::Error::from)
            },
            |directory, name| {
                rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::REMOVEDIR)
                    .map_err(std::io::Error::from)
            },
        )
        .unwrap();
    assert!(removed);
    let quarantine = quarantine_path.unwrap();
    assert!(!quarantine.exists());
    assert!(!stage.exists());
    assert!(marker.is_file());

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!marker.exists());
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
fn prune_recovers_removed_stage_after_holder_recorded_before_quarantine_move() {
    let fixture = build_fixture("prune-holder-recorded-before-quarantine-move");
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
    let holder = tempfile::Builder::new()
        .prefix(git_engine::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let holder_metadata = std::fs::metadata(&holder).unwrap();
    std::fs::remove_dir_all(&stage).unwrap();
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
                "staging_device": staged.dev(),
                "staging_inode": staged.ino(),
                "quarantine_device": quarantined.dev(),
                "quarantine_inode": quarantined.ino(),
                "stage_token_identity": [stage_token_metadata.dev(), stage_token_metadata.ino()],
                "holder": {
                    "path": holder,
                    "identity": [holder_metadata.dev(), holder_metadata.ino()],
                },
            },
        }))
        .unwrap(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!marker.exists());
    assert!(!holder.exists());
    assert!(!quarantine.exists());
    assert!(!stage.exists());
}

#[cfg(unix)]
#[test]
fn reconciliation_completes_removed_stage_with_token_inside_recorded_holder() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let token_metadata = std::fs::metadata(&stage_token).unwrap();
    let holder = tempfile::Builder::new()
        .prefix(git_engine::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let holder_metadata = std::fs::metadata(&holder).unwrap();
    std::fs::rename(&quarantine, holder.join(quarantine.file_name().unwrap())).unwrap();
    std::fs::remove_dir_all(&stage).unwrap();

    let identity = git_engine::staged_directory_removal::StagedQuarantineIdentity {
        staged: (staged.dev(), staged.ino()),
        quarantine: (quarantined.dev(), quarantined.ino()),
        stage_token: Some((token_metadata.dev(), token_metadata.ino())),
        sidecar: None,
        holder: Some(git_engine::staged_directory_removal::StagedQuarantineHolder {
            path: holder.clone(),
            identity: (holder_metadata.dev(), holder_metadata.ino()),
        }),
    };
    let mut changed_holder = identity.clone();
    changed_holder.holder = Some(git_engine::staged_directory_removal::StagedQuarantineHolder {
        path: holder.clone(),
        identity: (staged.dev(), staged.ino()),
    });
    let rejected = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        changed_holder,
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();
    assert!(matches!(
        rejected,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(
        std::fs::metadata(holder.join(quarantine.file_name().unwrap())).unwrap().ino(),
        quarantined.ino()
    );

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        identity,
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Removed
    ));
    assert!(!holder.exists());
    assert!(!quarantine.exists());
    assert!(!stage.exists());
}

#[cfg(unix)]
#[test]
fn reconciliation_retries_after_holder_recorded_before_quarantine_move() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let token_metadata = std::fs::metadata(&stage_token).unwrap();
    let holder = tempfile::Builder::new()
        .prefix(git_engine::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let holder_metadata = std::fs::metadata(&holder).unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged.dev(), staged.ino()),
            quarantine: (quarantined.dev(), quarantined.ino()),
            stage_token: Some((token_metadata.dev(), token_metadata.ino())),
            sidecar: None,
            holder: Some(git_engine::staged_directory_removal::StagedQuarantineHolder {
                path: holder.clone(),
                identity: (holder_metadata.dev(), holder_metadata.ino()),
            }),
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Staged
    ));
    assert!(!holder.exists());
    assert!(!quarantine.exists());
    assert_eq!(std::fs::metadata(&stage).unwrap().ino(), staged.ino());
}

#[cfg(unix)]
#[test]
fn reconciliation_preserves_changed_quarantine_inside_recorded_holder() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let token_metadata = std::fs::metadata(&stage_token).unwrap();
    let holder = tempfile::Builder::new()
        .prefix(git_engine::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let holder_metadata = std::fs::metadata(&holder).unwrap();
    let saved = holder.join(SAVED_QUARANTINE_NAME);
    std::fs::rename(&quarantine, &saved).unwrap();
    let replacement = holder.join(quarantine.file_name().unwrap());
    std::fs::create_dir(&replacement).unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged.dev(), staged.ino()),
            quarantine: (quarantined.dev(), quarantined.ino()),
            stage_token: Some((token_metadata.dev(), token_metadata.ino())),
            sidecar: None,
            holder: Some(git_engine::staged_directory_removal::StagedQuarantineHolder {
                path: holder,
                identity: (holder_metadata.dev(), holder_metadata.ino()),
            }),
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(std::fs::metadata(&saved).unwrap().ino(), quarantined.ino());
    assert!(replacement.is_dir());
    assert_eq!(
        std::fs::read(saved.join(QUARANTINE_STAGE_TOKEN_FILE)).unwrap(),
        token.as_encoded_bytes()
    );
}

#[cfg(unix)]
#[test]
fn prune_preserves_unrelated_quarantine_with_mismatched_token_identity() {
    let fixture = build_fixture("prune-unrelated-quarantine-valid-stage");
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
    let staged_identity = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let quarantine_identity = std::fs::metadata(&quarantine).unwrap();
    std::fs::write(quarantine.join(QUARANTINE_STAGE_TOKEN_FILE), token).unwrap();
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    std::fs::write(&sidecar, b"unrelated finder data").unwrap();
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
                "stage_token_identity": [quarantine_identity.dev(), quarantine_identity.ino()],
                "sidecar_identity": [std::fs::metadata(&sidecar).unwrap().dev(), std::fs::metadata(&sidecar).unwrap().ino()],
            },
        }))
        .unwrap(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(result.unrecovered_staged_paths.contains(&quarantine.to_string_lossy().into_owned()));
    assert!(marker.is_file());
    assert!(stage.join(REMOVAL_PROVENANCE_FILE).is_file());
    assert!(!stage.join(MACOS_FINDER_FILE).exists());
    assert!(quarantine.is_dir());
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"unrelated finder data");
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
fn reconciliation_preserves_quarantine_sidecar_with_mismatched_recorded_identity() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    std::fs::write(&sidecar, b"recorded finder data").unwrap();
    let recorded_sidecar = std::fs::metadata(&sidecar).unwrap();
    std::fs::rename(&sidecar, root.path().join("saved-sidecar")).unwrap();
    std::fs::write(&sidecar, b"late finder data").unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged.dev(), staged.ino()),
            quarantine: (quarantined.dev(), quarantined.ino()),
            stage_token: Some((stage_token_metadata.dev(), stage_token_metadata.ino())),
            sidecar: Some((recorded_sidecar.dev(), recorded_sidecar.ino())),
            holder: None,
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"late finder data");
    assert!(!stage.join(MACOS_FINDER_FILE).exists());
    assert!(quarantine.join(QUARANTINE_STAGE_TOKEN_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn reconciliation_preserves_quarantine_with_mismatched_stage_token_identity() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged.dev(), staged.ino()),
            quarantine: (quarantined.dev(), quarantined.ino()),
            stage_token: Some((staged.dev(), staged.ino())),
            sidecar: None,
            holder: None,
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(std::fs::metadata(&stage_token).unwrap().ino(), stage_token_metadata.ino());
    assert_eq!(std::fs::read(&stage_token).unwrap(), token.as_encoded_bytes());
    assert!(stage.join(REMOVAL_PROVENANCE_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn reconciliation_restores_quarantine_sidecar_with_recorded_identity() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    std::fs::write(&sidecar, b"recorded finder data").unwrap();
    let recorded_sidecar = std::fs::metadata(&sidecar).unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged.dev(), staged.ino()),
            quarantine: (quarantined.dev(), quarantined.ino()),
            stage_token: Some((stage_token_metadata.dev(), stage_token_metadata.ino())),
            sidecar: Some((recorded_sidecar.dev(), recorded_sidecar.ino())),
            holder: None,
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Staged
    ));
    assert!(!quarantine.exists());
    assert_eq!(std::fs::read(stage.join(MACOS_FINDER_FILE)).unwrap(), b"recorded finder data");
    assert_eq!(
        std::fs::metadata(stage.join(MACOS_FINDER_FILE)).unwrap().ino(),
        recorded_sidecar.ino()
    );
}

#[cfg(unix)]
#[test]
fn reconciliation_restores_stage_token_when_quarantine_rmdir_fails() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let identity = git_engine::staged_directory_removal::StagedQuarantineIdentity {
        staged: (staged.dev(), staged.ino()),
        quarantine: (quarantined.dev(), quarantined.ino()),
        stage_token: Some((stage_token_metadata.dev(), stage_token_metadata.ino())),
        sidecar: None,
        holder: None,
    };
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine_with(
        &stage,
        &quarantine,
        identity.clone(),
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
        |parent, name| {
            let directory = rustix::fs::openat(
                parent,
                name,
                rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY,
                rustix::fs::Mode::empty(),
            )?;
            let file = rustix::fs::openat(
                &directory,
                MACOS_FINDER_FILE,
                rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::CREATE | rustix::fs::OFlags::EXCL,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            )?;
            std::io::Write::write_all(&mut std::fs::File::from(file), b"late finder data")?;
            rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                .map_err(std::io::Error::from)
        },
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(std::fs::read(&stage_token).unwrap(), token.as_encoded_bytes());
    assert_eq!(std::fs::metadata(&stage_token).unwrap().ino(), stage_token_metadata.ino());
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"late finder data");
    std::fs::remove_file(&sidecar).unwrap();
    let retried = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        identity,
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();
    assert!(matches!(
        retried,
        git_engine::staged_directory_removal::QuarantineReconciliation::Staged
    ));
    assert!(!quarantine.exists());
}

#[cfg(unix)]
#[test]
fn reconciliation_preserves_replacement_swapped_inside_recorded_holder() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantine_name = quarantine.file_name().unwrap();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let holder_path = std::cell::RefCell::new(None);

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine_with(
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
            *holder_path.borrow_mut() = Some(holder.path);
            Ok(())
        },
        |holder, name| {
            rustix::fs::renameat(holder, name, holder, SAVED_QUARANTINE_NAME)?;
            let path = holder_path.borrow();
            let path = path.as_ref().ok_or(std::io::ErrorKind::InvalidData)?;
            std::fs::create_dir(path.join(name))
        },
    )
    .unwrap();

    let holder_path = holder_path.into_inner().unwrap();
    let replacement = holder_path.join(quarantine_name);
    let recorded = holder_path.join(SAVED_QUARANTINE_NAME);
    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert!(replacement.is_dir());
    assert_eq!(std::fs::metadata(&recorded).unwrap().ino(), quarantined.ino());
    assert_eq!(
        std::fs::read(holder_path.join(QUARANTINE_STAGE_TOKEN_FILE)).unwrap(),
        token.as_encoded_bytes()
    );
    assert!(stage.join(REMOVAL_PROVENANCE_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn reconciliation_preserves_replacement_after_quarantine_directory_swap() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let staged = std::fs::metadata(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantined = std::fs::metadata(&quarantine).unwrap();
    let stage_token = quarantine.join(QUARANTINE_STAGE_TOKEN_FILE);
    std::fs::write(&stage_token, token.as_encoded_bytes()).unwrap();
    let stage_token_metadata = std::fs::metadata(&stage_token).unwrap();
    let saved = root.path().join(SAVED_QUARANTINE_NAME);

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine_with(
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
        |_| Ok(()),
        |parent, name| {
            if quarantine.exists() {
                std::fs::rename(&quarantine, &saved)?;
            }
            std::fs::create_dir(&quarantine)?;
            rustix::fs::unlinkat(parent, name, rustix::fs::AtFlags::REMOVEDIR)
                .map_err(std::io::Error::from)
        },
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert!(quarantine.is_dir());
    assert!(!saved.exists());
    assert!(stage.join(REMOVAL_PROVENANCE_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn prune_preserves_forged_quarantine_when_staged_provenance_is_missing() {
    let fixture = build_fixture("prune-forged-quarantine-missing-stage");
    let checkout = fixture.path.join(FEATURE_WORKTREE_PATH);
    let staging_root = fixture.path.join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let token = format!("{CHECKOUT_STAGING_PREFIX}forged");
    let stage = staging_root.join(&token);
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let quarantine_identity = std::fs::metadata(&quarantine).unwrap();
    let allowed_file = quarantine.join(REMOVAL_PROVENANCE_FILE);
    std::fs::write(&allowed_file, &token).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(&token);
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
                "staging_device": quarantine_identity.dev(),
                "staging_inode": quarantine_identity.ino(),
                "quarantine_device": quarantine_identity.dev(),
                "quarantine_inode": quarantine_identity.ino(),
            },
        }))
        .unwrap(),
    )
    .unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.contains(&marker.to_string_lossy().into_owned()));
    assert!(result.unrecovered_staged_paths.contains(&quarantine.to_string_lossy().into_owned()));
    assert!(marker.is_file());
    assert_eq!(std::fs::read(&allowed_file).unwrap(), token.as_bytes());
}

#[cfg(unix)]
#[test]
fn reconciliation_preserves_late_sidecar_when_stage_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let staged_identity = std::fs::metadata(&stage).unwrap();
    std::fs::remove_dir(&stage).unwrap();
    let quarantine = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(root.path())
        .unwrap()
        .keep();
    let quarantine_identity = std::fs::metadata(&quarantine).unwrap();
    let token = stage.file_name().unwrap();
    std::fs::write(quarantine.join(QUARANTINE_STAGE_TOKEN_FILE), token.as_encoded_bytes()).unwrap();
    std::fs::write(quarantine.join(REMOVAL_PROVENANCE_FILE), token.as_encoded_bytes()).unwrap();
    let sidecar = quarantine.join(MACOS_FINDER_FILE);
    std::fs::write(&sidecar, b"late sidecar").unwrap();

    let result = git_engine::staged_directory_removal::reconcile_staged_directory_quarantine(
        &stage,
        &quarantine,
        git_engine::staged_directory_removal::StagedQuarantineIdentity {
            staged: (staged_identity.dev(), staged_identity.ino()),
            quarantine: (quarantine_identity.dev(), quarantine_identity.ino()),
            stage_token: None,
            sidecar: None,
            holder: None,
        },
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |_| Ok(()),
    )
    .unwrap();

    assert!(matches!(
        result,
        git_engine::staged_directory_removal::QuarantineReconciliation::Unrecovered
    ));
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"late sidecar");
    assert_eq!(
        std::fs::read(quarantine.join(REMOVAL_PROVENANCE_FILE)).unwrap(),
        token.as_encoded_bytes()
    );
}

#[cfg(unix)]
#[test]
fn prune_restores_staging_from_recorded_quarantine_before_removal() {
    let fixture = build_fixture("prune-recorded-quarantine-with-stage");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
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
    std::fs::rename(&stage, quarantine.join(token)).unwrap();
    std::fs::rename(
        quarantine.join(token).join(REMOVAL_PROVENANCE_FILE),
        quarantine.join(REMOVAL_PROVENANCE_FILE),
    )
    .unwrap();
    std::fs::remove_dir_all(&checkout).unwrap();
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
            },
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(marker.is_file());
    assert!(quarantine.join(token).is_dir());

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!stage.exists());
    assert!(!quarantine.exists());
    assert!(!marker.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn prune_refuses_oversize_quarantine_marker_before_moving_staging() {
    let root = tempfile::tempdir().expect("scratch root must be creatable");
    let mut path = root.path().to_path_buf();
    for _ in 0..QUOTED_PATH_COMPONENTS {
        path.push("\"".repeat(QUOTED_PATH_COMPONENT_LENGTH));
    }
    let fixture = build_fixture_at(path.join("repository"));
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root =
        checkout.parent().expect("checkout must have a parent").join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).expect("staging root must be creatable");
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .expect("staging directory must be creatable")
        .keep();
    let token =
        stage.file_name().and_then(|name| name.to_str()).expect("stage token must be UTF-8");
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token)
        .expect("staging provenance must be writable");
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).expect("recovery directory must be creatable");
    let marker = recovery.join(token);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let provenance = serde_json::json!({
        "repository_identity": fixture.repo.commondir().canonicalize().expect("repository identity must resolve"),
        "original_checkout": checkout,
        "admin": admin,
        "staging_directory": stage,
        "token": token,
    });
    let initial = serde_json::to_vec(&provenance).expect("initial marker must serialize");
    let mut updated = provenance;
    updated["quarantine"] = serde_json::json!({
        "path": staging_root.join(STAGED_DELETE_QUARANTINE_PREFIX),
        "staging_device": 1,
        "staging_inode": 1,
        "quarantine_device": 1,
        "quarantine_inode": 1,
    });
    let updated = serde_json::to_vec(&updated).expect("updated marker must serialize");
    assert!(initial.len() <= MAX_REMOVAL_PROVENANCE_BYTES);
    assert!(updated.len() > MAX_REMOVAL_PROVENANCE_BYTES);
    std::fs::write(&marker, &initial).expect("initial marker must be writable");
    std::fs::remove_dir_all(&checkout).expect("checkout must be removable");

    let error = git_engine::prune_worktrees(repo_path(&fixture))
        .expect_err("oversize quarantine marker must be refused");

    assert!(
        matches!(&error, Error::Worktree { operation: "prune", detail } if detail == REMOVAL_PROVENANCE_TOO_LARGE),
        "unexpected error: {error}"
    );
    assert!(stage.is_dir(), "staging must remain at its recorded path");
    assert_eq!(std::fs::read(&marker).expect("marker must remain readable"), initial);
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

#[cfg(unix)]
#[test]
fn prune_recovers_recorded_directory_disguised_as_staging_sidecar() {
    let fixture = build_fixture("prune-directory-sidecar");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = PathBuf::from(added.worktree.path);
    let staging_root = checkout.parent().unwrap().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir_all(&staging_root).unwrap();
    let stage = staging_root.join(RECOVERABLE_STAGE_NAME);
    std::fs::create_dir(&stage).unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), RECOVERABLE_STAGE_NAME).unwrap();
    let unexpected = stage.join(MACOS_FINDER_FILE);
    std::fs::create_dir(&unexpected).unwrap();
    std::fs::write(unexpected.join("keep"), b"unrelated").unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(RECOVERABLE_STAGE_NAME);
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
            "original_checkout": checkout,
            "admin": admin,
            "staging_directory": stage,
            "token": RECOVERABLE_STAGE_NAME,
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::remove_dir_all(&checkout).unwrap();

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.pruned_registrations.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    assert_eq!(result.recovered_staged_paths, vec![stage.to_string_lossy().into_owned()]);
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!unexpected.exists());
    assert!(!marker.exists());
}

fn assert_prune_continues_after_unrecoverable_staged_gitlink(
    fixture_name: &str,
    gitlink_contents: Option<&[u8]>,
) {
    let fixture = build_fixture(fixture_name);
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
    let unrecoverable = staging_root.join(UNRECOVERABLE_STAGE_NAME);
    let recoverable = staging_root.join(RECOVERABLE_STAGE_NAME);
    std::fs::create_dir_all(&unrecoverable).unwrap();
    std::fs::create_dir(&recoverable).unwrap();
    let staged_checkout = unrecoverable.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&checkout, &staged_checkout).unwrap();
    let gitlink = staged_checkout.join(GITLINK_FILE);
    match gitlink_contents {
        Some(contents) => std::fs::write(&gitlink, contents).unwrap(),
        None => std::fs::remove_file(&gitlink).unwrap(),
    }
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    for stage in [&unrecoverable, &recoverable] {
        let token = stage.file_name().unwrap().to_str().unwrap();
        std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
        std::fs::write(
            recovery.join(token),
            serde_json::to_vec(&serde_json::json!({
                "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
                "original_checkout": &checkout,
                "admin": &admin,
                "staging_directory": stage,
                "token": token,
            }))
            .unwrap(),
        )
        .unwrap();
    }
    assert!(unrecoverable.join(STAGED_CHECKOUT_DIRECTORY).is_dir());
    assert!(recoverable.is_dir());
    assert_eq!(std::fs::read_dir(&recovery).unwrap().count(), EXPECTED_REMOVAL_MARKER_COUNT);

    let result = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(result.pruned_registrations.len(), EXPECTED_PRUNED_WORKTREE_COUNT);
    let mut expected = vec![
        recovery.join(UNRECOVERABLE_STAGE_NAME).to_string_lossy().into_owned(),
        unrecoverable.to_string_lossy().into_owned(),
    ];
    assert_eq!(expected.len(), EXPECTED_REMOVAL_MARKER_COUNT);
    expected.sort();
    assert_eq!(result.unrecovered_staged_paths, expected);
    assert!(unrecoverable.join(STAGED_CHECKOUT_DIRECTORY).is_dir());
    assert!(recovery.join(UNRECOVERABLE_STAGE_NAME).is_file());
    assert!(!recoverable.exists());
    assert!(!recovery.join(RECOVERABLE_STAGE_NAME).exists());
}

#[test]
fn prune_reports_staged_checkout_with_missing_gitlink_and_recovers_other_marker() {
    assert_prune_continues_after_unrecoverable_staged_gitlink("prune-missing-staged-gitlink", None);
}

#[test]
fn prune_reports_staged_checkout_with_invalid_gitlink_and_recovers_other_marker() {
    assert_prune_continues_after_unrecoverable_staged_gitlink(
        "prune-invalid-staged-gitlink",
        Some(INVALID_UTF8_GITLINK),
    );
}

#[test]
fn prune_reports_invalid_marker_outside_known_worktree_parents() {
    let fixture = build_fixture("prune-foreign-removal-marker");
    let outside = tempfile::tempdir().unwrap();
    let staging_root = outside.path().join(REMOVAL_STAGING_DIRECTORY);
    std::fs::create_dir(&staging_root).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(CHECKOUT_STAGING_PREFIX)
        .tempdir_in(&staging_root)
        .unwrap()
        .keep();
    let token = stage.file_name().unwrap().to_str().unwrap();
    std::fs::write(stage.join(REMOVAL_PROVENANCE_FILE), token).unwrap();
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir(&recovery).unwrap();
    let marker = recovery.join(token);
    std::fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({
            "repository_identity": outside.path(),
            "original_checkout": outside.path().join("checkout"),
            "admin": fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join("missing"),
            "staging_directory": stage,
            "token": token,
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(stage.is_dir());
    assert!(marker.is_file());

    let pruned = git_engine::prune_worktrees(repo_path(&fixture)).unwrap();

    assert_eq!(pruned.unrecovered_staged_paths, vec![marker.to_string_lossy().into_owned()]);
    assert!(stage.is_dir());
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
fn remove_worktree_preserves_checkout_when_registration_is_not_a_directory() {
    let fixture = build_fixture("remove-admin-not-directory");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = Path::new(&added.worktree.path);
    let admin_parent = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY);
    let admin = admin_parent.join(FEATURE_WORKTREE_NAME);
    let saved_admin = admin_parent.join(SAVED_ADMIN_DIRECTORY);
    std::fs::rename(&admin, &saved_admin).expect("registration must be movable");
    std::fs::write(&admin, "blocked").expect("non-directory registration must be creatable");
    git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("non-directory registration must prevent removal");
    assert!(checkout.join(README_FILE).exists());
    assert!(admin.is_file());
    assert!(saved_admin.is_dir());
    std::fs::remove_file(&admin).expect("non-directory registration must be removable");
    std::fs::rename(&saved_admin, &admin).expect("registration must be restorable");
    Repository::open(checkout).expect("restored checkout must open as a worktree");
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
fn remove_worktree_refuses_clean_populated_submodule_without_deleting_anything() {
    let fixture = build_fixture("remove-clean-submodule");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = Path::new(&added.worktree.path);
    let module_path = checkout.join(SUBMODULE_DIRECTORY);
    let module = Repository::init(&module_path).unwrap();
    std::fs::write(module_path.join(SUBMODULE_FILE), "module content\n").unwrap();
    let mut module_index = module.index().unwrap();
    module_index.add_path(Path::new(SUBMODULE_FILE)).unwrap();
    module_index.write().unwrap();
    let module_tree_oid = module_index.write_tree().unwrap();
    let module_tree = module.find_tree(module_tree_oid).unwrap();
    let signature = Signature::now("GitVane", "gitvane@example.com").unwrap();
    let module_tip = module
        .commit(Some("HEAD"), &signature, &signature, "module commit", &module_tree, &[])
        .unwrap();
    let linked = Repository::open(checkout).unwrap();
    let mut index = linked.index().unwrap();
    let mut gitlink = index.get_path(Path::new(README_FILE), 0).unwrap();
    gitlink.mode = 0o160000;
    gitlink.id = module_tip;
    gitlink.path = SUBMODULE_DIRECTORY.as_bytes().to_vec();
    index.add(&gitlink).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = linked.find_tree(tree_oid).unwrap();
    let parent = linked.head().unwrap().peel_to_commit().unwrap();
    linked.commit(Some("HEAD"), &signature, &signature, "add module", &tree, &[&parent]).unwrap();
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(false).include_ignored(false);
    let statuses = linked.statuses(Some(&mut options)).unwrap();
    assert_eq!(statuses.len(), 0);
    assert_eq!(index.get_path(Path::new(SUBMODULE_DIRECTORY), 0).unwrap().id, module_tip);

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
        .expect_err("a clean populated submodule must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert_eq!(
        std::fs::read_to_string(module_path.join(SUBMODULE_FILE)).unwrap(),
        "module content\n"
    );
    assert!(checkout.join(GITLINK_FILE).is_file());
    assert!(module_path.join(GITLINK_FILE).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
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
fn staged_admin_modules_added_after_staging_restore_admin_and_refuse_removal() {
    let fixture = build_fixture("staged-admin-modules-race");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let reservation = tempfile::Builder::new()
        .prefix(ADMIN_STAGING_PREFIX)
        .tempdir_in(fixture.repo.commondir())
        .unwrap();
    let staged_admin = reservation.path().to_path_buf();
    reservation.close().unwrap();
    assert!(!staged_admin_removal::admin_modules_present(&admin).unwrap());
    std::fs::rename(&admin, &staged_admin).unwrap();
    let module = staged_admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE);
    std::fs::create_dir(module.parent().unwrap()).unwrap();
    std::fs::write(&module, "retained module object\n").unwrap();

    let error = staged_admin_removal::refuse_staged_admin_modules(&admin, &staged_admin)
        .expect_err("new modules entry must refuse staged admin deletion");

    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert_eq!(
        std::fs::read_to_string(admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE)).unwrap(),
        "retained module object\n"
    );
    assert!(!staged_admin.exists());
    assert!(Path::new(&added.worktree.path).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn modules_added_before_final_staged_deletion_preserve_checkout() {
    let fixture = build_fixture("modules-before-final-staged-deletion");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let module = admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE);

    let error = git_engine::remove_worktree_with(
        repo_path(&fixture),
        &added.worktree.path,
        0,
        |staged_admin| {
            let staged_module = staged_admin.join(MODULES_DIRECTORY).join(SUBMODULE_FILE);
            std::fs::create_dir(staged_module.parent().unwrap()).unwrap();
            std::fs::write(staged_module, MODULE_CONTENT).unwrap();
        },
    )
    .expect_err("modules must block removal before checkout deletion");

    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert_eq!(std::fs::read(&module).unwrap(), MODULE_CONTENT);
    assert!(Path::new(&added.worktree.path).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[cfg(unix)]
#[test]
fn preview_and_remove_worktree_refuse_admin_modules_symlink() {
    let fixture = build_fixture("remove-admin-modules-symlink");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let outside = tempfile::tempdir().unwrap();
    let module_file = outside.path().join(SUBMODULE_FILE);
    std::fs::write(&module_file, "retained module object\n").unwrap();
    let modules = admin.join(MODULES_DIRECTORY);
    std::os::unix::fs::symlink(outside.path(), &modules).unwrap();

    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &WorktreeRemoveWithBranchRequest {
            worktree_path: added.worktree.path.clone(),
            branch_name: FEATURE_BRANCH.to_owned(),
        },
    )
    .unwrap();
    assert!(
        consequence
            .blockers
            .iter()
            .any(|blocker| matches!(blocker, ConsequenceBlocker::NestedRepository { .. }))
    );

    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("admin modules symlink must prevent unforced removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(std::fs::symlink_metadata(&modules).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&module_file).unwrap(), "retained module object\n");
    assert!(Path::new(&added.worktree.path).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[test]
fn remove_worktree_allows_ignored_nested_repository() {
    let fixture = build_fixture("remove-ignored-repository");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(fixture.repo.path().join("info/exclude"), "build/\n").unwrap();
    let nested = Path::new(&added.worktree.path).join("build/nested");
    Repository::init(&nested).unwrap();
    assert!(nested.join(GITLINK_FILE).is_dir());
    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("an ignored nested repository must not block removal");
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(!nested.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
}

#[test]
fn remove_worktree_allows_ignored_nested_bare_repository() {
    let fixture = build_fixture("remove-ignored-bare-repository");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(fixture.repo.path().join("info/exclude"), "build/\n").unwrap();
    let nested = Path::new(&added.worktree.path).join("build/nested.git");
    Repository::init_bare(&nested).unwrap();
    assert!(nested.join(HEAD_FILE).is_file());
    assert!(nested.join("objects").is_dir());
    let removed = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("an ignored nested bare repository must not block removal");
    assert_eq!(removed.worktree.path, added.worktree.path);
    assert!(!nested.exists());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_err());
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
fn remove_worktree_refuses_nested_repository_in_tracked_directory() {
    let fixture = build_fixture("remove-tracked-directory-repository");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let checkout = Path::new(&added.worktree.path);
    let tracked = checkout.join("tracked");
    std::fs::create_dir(&tracked).unwrap();
    std::fs::write(tracked.join("file"), "tracked content\n").unwrap();
    let linked = Repository::open(checkout).unwrap();
    let mut index = linked.index().unwrap();
    index.add_path(Path::new("tracked/file")).unwrap();
    index.write().unwrap();
    assert!(index.get_path(Path::new("tracked/file"), 0).is_some());
    let tree_oid = index.write_tree().unwrap();
    let tree = linked.find_tree(tree_oid).unwrap();
    let parent = linked.head().unwrap().peel_to_commit().unwrap();
    let signature = test_signature();
    linked
        .commit(Some("HEAD"), &signature, &signature, "add tracked directory", &tree, &[&parent])
        .unwrap();
    Repository::init(&tracked).unwrap();
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(false).include_ignored(false);
    let statuses = linked.statuses(Some(&mut options)).unwrap();
    assert_eq!(statuses.len(), 0);

    let error = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect_err("a nested repository inside a tracked directory must prevent removal");
    assert!(matches!(error, Error::Worktree { operation: "remove", detail }
        if detail.contains("nested repository")));
    assert!(tracked.join(GITLINK_FILE).is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
}

#[cfg(unix)]
#[test]
fn preview_worktree_removal_lists_ignored_directory_without_walking_it() {
    let fixture = build_fixture("preview-unreadable-ignored");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::write(fixture.repo.path().join("info/exclude"), "build/\n").unwrap();
    let ignored = Path::new(&added.worktree.path).join("build");
    std::fs::create_dir(&ignored).unwrap();
    std::fs::write(ignored.join("generated"), "generated").unwrap();
    let restore = RestorePermissions::deny(ignored);
    let consequence = git_engine::preview_worktree_removal_with_branch(
        repo_path(&fixture),
        &WorktreeRemoveWithBranchRequest {
            worktree_path: added.worktree.path.clone(),
            branch_name: FEATURE_BRANCH.to_owned(),
        },
    )
    .expect("an unreadable ignored directory must not block preview");
    assert_eq!(consequence.discarded_paths, vec!["build/"]);
    assert_eq!(consequence.removed_worktree_paths, vec![added.worktree.path.clone()]);
    assert!(consequence.blockers.is_empty());
    drop(restore);
    git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
        .expect("ignored output must not block removal");
}

#[test]
fn remove_worktree_refuses_untracked_file_with_kind_counts() {
    let fixture = build_fixture("remove-untracked-count");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let untracked = Path::new(&added.worktree.path).join(DIRTY_FILE);
    std::fs::write(&untracked, "untracked").unwrap();
    let error =
        git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0).unwrap_err();
    assert!(matches!(error, Error::WorktreeRemoveDirtyCounts { modified: 0, untracked: 1, .. }));
    assert!(untracked.exists());
}

#[test]
fn remove_worktree_refuses_modified_file_with_kind_counts() {
    let fixture = build_fixture("remove-modified-count");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let tracked = Path::new(&added.worktree.path).join(README_FILE);
    std::fs::write(&tracked, "modified").unwrap();
    let error =
        git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0).unwrap_err();
    assert!(matches!(error, Error::WorktreeRemoveDirtyCounts { modified: 1, untracked: 0, .. }));
    assert!(tracked.exists());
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
fn remove_worktree_reports_a_plain_not_a_working_tree_message() {
    let fixture = build_fixture("remove-missing");
    let missing_path = fixture.path.join("does-not-exist").join("nested");
    let missing_path_text = missing_path.to_str().expect("UTF-8 missing path").to_string();

    let err = git_engine::remove_worktree(repo_path(&fixture), &missing_path_text, 0)
        .expect_err("a nonexistent path must not be a working tree");
    assert!(matches!(
        &err,
        Error::WorktreeNotAWorkingTree { worktree_path } if worktree_path == &missing_path_text
    ));
    assert_eq!(err.to_string(), format!("'{missing_path_text}' is not a working tree"));
}

#[test]
fn list_worktrees_from_linked_worktree_includes_main_worktree() {
    let fixture = build_fixture("linked-list");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");

    let worktrees =
        git_engine::list_worktrees(&added.worktree.path).expect("worktrees must list from link");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let main_path = fixture.path.to_string_lossy().into_owned();
    assert!(
        worktrees.iter().any(|worktree| worktree.path == main_path),
        "main worktree must be listed"
    );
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
fn prune_worktrees_removes_prunable_worktree_metadata() {
    let fixture = build_fixture("prune");
    git_engine::add_worktree(
        repo_path(&fixture),
        PRUNABLE_WORKTREE_NAME,
        PRUNABLE_WORKTREE_PATH,
        PRUNABLE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    std::fs::remove_dir_all(worktree_path(&fixture, PRUNABLE_WORKTREE_PATH))
        .expect("worktree directory must be removable");

    let pruned = git_engine::prune_worktrees(repo_path(&fixture)).expect("worktrees must prune");
    assert_population_and_count(
        pruned.pruned_registrations.len(),
        EXPECTED_PRUNED_WORKTREE_COUNT,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    assert_eq!(
        pruned.pruned_registrations[0].path,
        worktree_path(&fixture, PRUNABLE_WORKTREE_PATH).to_string_lossy().into_owned()
    );
    assert!(pruned.unrecovered_staged_paths.is_empty());

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_PRIMARY_WORKTREE_COUNT,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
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
fn batch_worktree_state_requests_reject_duplicate_and_oversized_path_sets() {
    let duplicate_paths = vec!["/repo/worktree".to_owned(), "/repo/worktree".to_owned()];
    let duplicate_error = git_engine::get_worktree_states_with_hook(
        "",
        &duplicate_paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect_err("duplicate worktree paths must be rejected");
    assert!(matches!(duplicate_error, shared_errors::Error::Validation { .. }));

    let oversized_paths: Vec<String> = (0..=git_engine::MAX_WORKTREE_STATE_PATHS)
        .map(|index| format!("/repo/worktree-{index}"))
        .collect();
    assert!(oversized_paths.len() >= 2, "expected multiple requested paths");
    assert!(oversized_paths.len() > git_engine::MAX_WORKTREE_STATE_PATHS);
    let oversized_error = git_engine::get_worktree_states_with_hook(
        "",
        &oversized_paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect_err("oversized worktree path batches must be rejected");
    assert!(matches!(oversized_error, shared_errors::Error::Validation { .. }));
}

#[test]
fn batch_states_include_multiple_linked_worktrees_once_each() {
    let source = include_str!("../src/worktrees.rs");
    let collector = source
        .split_once("fn collect_worktree_records(")
        .expect("batch collector must exist")
        .1
        .split_once("fn worktree_sort_key(")
        .expect("batch collector must precede sort key")
        .0;
    assert!(collector.contains("seen.insert(record.path.clone())"));
    assert!(!collector.contains("push_worktree_record("));

    let fixture = build_fixture("batch-multiple-linked");
    let first = git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_FIRST_WORKTREE_NAME,
        ORDER_FIRST_WORKTREE_PATH,
        ORDER_FIRST_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("first worktree must be created");
    let second = git_engine::add_worktree(
        repo_path(&fixture),
        ORDER_SECOND_WORKTREE_NAME,
        ORDER_SECOND_WORKTREE_PATH,
        ORDER_SECOND_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("second worktree must be created");
    let paths = vec![first.worktree.path, second.worktree.path];
    let registered_population = fixture.repo.worktrees().expect("worktrees must enumerate").len();
    assert_eq!(registered_population, paths.len());
    let states = git_engine::get_worktree_states_with_hook(
        repo_path(&fixture),
        &paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect("batch read must succeed");
    assert_eq!(states.len(), registered_population);
    for (requested, read) in paths.iter().zip(&states) {
        assert_eq!(&read.path, requested);
        assert_eq!(read.state.as_ref().expect("state must exist").worktree.path, *requested);
        assert!(read.error.is_none());
    }
}

#[test]
fn batch_states_refuse_unregistered_paths_without_filesystem_reasons() {
    let fixture = build_fixture("batch-unregistered-paths");
    let parent = fixture.path.parent().expect("fixture parent");
    let missing = parent.join("missing-unregistered-worktree");
    let present = parent.join("present-unregistered-worktree");
    std::fs::create_dir(&present).expect("present unrelated directory");
    let paths = vec![
        missing.to_str().expect("missing path").to_owned(),
        present.to_str().expect("present path").to_owned(),
    ];
    assert_eq!(paths.len(), 2);
    let reads = git_engine::get_worktree_states_with_hook(
        repo_path(&fixture),
        &paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .expect("unknown paths have typed read results");
    assert_eq!(reads.len(), paths.len());
    for read in &reads {
        assert!(read.state.is_none());
        assert!(read.unavailable_reason.is_none());
        assert!(read.error.as_deref().is_some_and(|error| error.contains("no worktree matches")));
    }
    assert_eq!(reads[0].error, reads[1].error);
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
fn prune_removes_a_missing_registration_listed_as_prunable() {
    let fixture = build_fixture("missing-listed-prunable");
    let added = git_engine::add_worktree(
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
    let prunable: Vec<_> = listed.iter().filter(|worktree| worktree.prunable).collect();
    assert_population_and_count(listed.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD, 1);
    assert_eq!(prunable.len(), 1);
    assert_eq!(prunable[0].path, added.worktree.path);
    assert_eq!(
        prunable[0].unavailable_reason,
        Some(shared_types::WorktreeUnavailableReason::Missing)
    );
    let pruned = git_engine::prune_worktrees(repo_path(&fixture)).expect("worktrees must prune");
    assert_eq!(pruned.pruned_registrations.len(), prunable.len());
    let after = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert!(after.iter().all(|worktree| !worktree.prunable));
    assert_eq!(after.len(), listed.len() - prunable.len());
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
fn list_worktrees_keeps_a_registered_worktree_with_corrupt_head() {
    let fixture = build_fixture("corrupt-linked-head");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let head = fixture
        .path
        .join(".git")
        .join(WORKTREE_ADMIN_DIRECTORY)
        .join(FEATURE_WORKTREE_NAME)
        .join(HEAD_FILE);
    std::fs::write(head, CORRUPT_WORKTREE_HEAD).expect("head must be corruptible");

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("other worktrees list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let corrupt = worktrees.iter().find(|worktree| worktree.path == added.worktree.path).unwrap();
    assert_eq!(
        corrupt.unavailable_reason,
        Some(shared_types::WorktreeUnavailableReason::InvalidRepository)
    );
    let state = git_engine::get_worktree_state(repo_path(&fixture), &added.worktree.path)
        .expect("corrupt worktree has typed state");
    assert_eq!(
        state.worktree.unavailable_reason,
        Some(shared_types::WorktreeUnavailableReason::InvalidRepository)
    );
    assert!(state.status.entries.is_empty());
}

#[cfg(unix)]
#[test]
fn list_worktrees_reports_replaced_admin_directory_as_unavailable() {
    let fixture = build_fixture("replaced-linked-admin");
    git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(FEATURE_WORKTREE_NAME);
    let saved = fixture.path.join(SAVED_ADMIN_DIRECTORY);
    std::fs::rename(&admin, saved).expect("admin directory must be movable");
    std::fs::create_dir(&admin).expect("replacement admin directory must be creatable");
    std::fs::write(admin.join(INDEX_FILE), REPLACED_ADMIN_CONTENT)
        .expect("replacement content must be writable");

    let worktrees = git_engine::list_worktrees(repo_path(&fixture)).expect("worktrees must list");
    assert_population_and_count(
        worktrees.len(),
        EXPECTED_WORKTREE_COUNT_AFTER_ADD,
        EXPECTED_PRIMARY_WORKTREE_COUNT,
    );
    let replaced = worktrees
        .iter()
        .find(|worktree| worktree.path == admin.to_str().expect("admin path must be UTF-8"))
        .expect("replaced admin directory must remain visible");
    assert_eq!(replaced.branch_name, None);
    assert_eq!(replaced.unavailable_reason, Some(WorktreeUnavailableReason::InvalidRepository));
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
#[cfg(unix)]
fn user_chosen_parent_component_resolves_after_directory_symlink() {
    let fixture = build_fixture("symlink-parent-component");
    let destination = fixture.path.join("nested").join("sub");
    std::fs::create_dir_all(&destination).expect("symlink destination must exist");
    create_directory_symlink(&destination, &fixture.path.join("alias"));
    let expected_path = fixture.path.join("nested").join("linked");
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "alias/../linked",
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::UserChosenPath,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must resolve through the symlink before its parent component");
    assert_eq!(added.worktree.path, expected_path.to_str().expect("UTF-8 target"));
    assert!(expected_path.is_dir());
    assert!(!fixture.path.join("linked").exists());
}

#[test]
fn user_chosen_control_character_path_has_an_accurate_error() {
    let fixture = build_fixture("invalid-control-path");
    let error = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "a\u{0007}b",
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::UserChosenPath,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("control character path must fail");
    assert!(
        matches!(error, Error::Worktree { operation: "add", detail } if detail == "worktree path must not contain control characters")
    );
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, git2::BranchType::Local).is_err());
}

fn assert_outside_worktree_overlap_error(nested: bool) {
    let fixture = build_fixture(if nested { "outside-nested" } else { "outside-existing" });
    let sibling = tempfile::tempdir_in(fixture.path.parent().expect("repository parent"))
        .expect("sibling directory");
    let linked_path = sibling.path().canonicalize().expect("canonical sibling");
    let linked_text = linked_path.to_str().expect("UTF-8 linked path");
    git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        linked_text,
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::OutsideRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("outside worktree must be created");
    let records = git_engine::list_worktrees(repo_path(&fixture)).expect("worktree records");
    assert_eq!(records.len(), EXPECTED_WORKTREE_COUNT_AFTER_ADD);
    let target = if nested { linked_path.join("nested") } else { linked_path.clone() };
    let relative = target
        .strip_prefix(fixture.path.parent().expect("repository parent"))
        .expect("sibling relative path");
    let expected = "worktree path must be outside existing linked worktrees";
    for record in &records {
        for input in [target.as_path(), relative] {
            let error = git_engine::add_worktree_with_placement(
                &record.path,
                ORDER_SECOND_WORKTREE_NAME,
                input.to_str().expect("UTF-8 target"),
                ORDER_SECOND_BRANCH,
                git_engine::WorktreePlacement::OutsideRepository,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect_err("registered worktree overlap must fail");
            if nested {
                assert!(
                    matches!(error, Error::Worktree { operation: "add", detail } if detail == expected)
                );
            } else {
                assert!(matches!(
                    error,
                    Error::WorktreePathRegistered {
                        operation: "add",
                        state: shared_errors::WorktreePathState::Occupied,
                        ref worktree_path,
                        ..
                    } if worktree_path.as_str() == linked_text
                ));
            }
        }
    }
    assert!(fixture.repo.find_branch(ORDER_SECOND_BRANCH, git2::BranchType::Local).is_err());
    assert!(fixture.repo.find_worktree(ORDER_SECOND_WORKTREE_NAME).is_err());
    assert!(linked_path.join("README.md").is_file());
    if nested {
        assert!(!target.exists());
    }
}

#[test]
fn outside_worktree_existing_linked_path_has_an_accurate_error() {
    assert_outside_worktree_overlap_error(false);
}

#[test]
fn outside_worktree_nested_linked_path_has_an_accurate_error() {
    assert_outside_worktree_overlap_error(true);
}

#[test]
fn outside_worktree_main_checkout_and_metadata_keep_repository_error() {
    let fixture = build_fixture("outside-main");
    for target in [fixture.path.clone(), fixture.path.join(".git").join("new-worktree")] {
        let error = git_engine::add_worktree_with_placement(
            repo_path(&fixture),
            FEATURE_WORKTREE_NAME,
            target.to_str().expect("UTF-8 target"),
            FEATURE_BRANCH,
            git_engine::WorktreePlacement::OutsideRepository,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect_err("main checkout and metadata must be rejected");
        assert!(matches!(error, Error::Worktree { operation: "add", detail }
            if detail == "worktree path must be outside the repository"));
    }
    assert!(fixture.repo.find_branch(FEATURE_BRANCH, git2::BranchType::Local).is_err());
}

#[test]
fn failed_worktree_add_preserves_empty_directory_and_new_branch_name() {
    let fixture = build_fixture("placement-rollback");
    git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("first worktree must be created");
    let empty = fixture.path.join("second-empty");
    std::fs::create_dir(&empty).expect("empty destination must exist");
    let branch = "branch-that-must-not-remain";
    let error = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "second-empty",
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("duplicate worktree name must fail");
    assert!(matches!(error, Error::Worktree { .. }));
    assert!(empty.is_dir());
    assert!(fixture.repo.find_branch(branch, git2::BranchType::Local).is_err());
    git_engine::add_worktree(
        repo_path(&fixture),
        "second-worktree",
        "second-empty",
        branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("retry with a free name must succeed");
}

#[test]
fn worktree_add_creates_missing_parent_directories() {
    let fixture = build_fixture("nested-parent");
    let target = fixture.path.join("nested").join("deeper").join("linked");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "nested/deeper/linked",
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("nested worktree add must succeed");
    assert_eq!(added.worktree.path, target.to_str().expect("UTF-8 target"));
    assert!(target.is_dir());
    assert!(fixture.repo.find_worktree(FEATURE_WORKTREE_NAME).is_ok());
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
fn failed_worktree_add_restores_an_existing_empty_target() {
    let fixture = build_fixture("empty-target-rollback");
    let target = fixture.path.join("empty-target");
    std::fs::create_dir(&target).expect("empty target");
    let current_branch = fixture.repo.head().expect("HEAD").shorthand().expect("branch").to_owned();
    let error = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        "empty-target",
        &current_branch,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("checked-out branch must fail");
    assert!(matches!(
        error,
        Error::WorktreeBranchCheckedOut { ref branch_name, .. } if *branch_name == current_branch
    ));
    assert!(target.is_dir());
    assert_eq!(std::fs::read_dir(&target).expect("empty target").count(), 0);
    assert!(!fixture.repo.commondir().join("worktrees").join(FEATURE_WORKTREE_NAME).exists());
}

#[test]
fn control_character_worktree_name_has_an_invalid_name_error() {
    let fixture = build_fixture("invalid-control-name");
    let error = git_engine::add_worktree(
        repo_path(&fixture),
        "\u{0007}",
        "linked",
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("control character name must fail");
    assert!(
        matches!(error, Error::Worktree { operation: "add", detail } if detail == "worktree name is invalid")
    );
}

#[test]
#[cfg(unix)]
fn user_chosen_absolute_alias_remains_addressable() {
    let fixture = build_fixture("absolute-alias");
    let parent = fixture.path.parent().expect("fixture parent");
    let target = fixture.path.with_extension("alias-linked");
    let _ = std::fs::remove_dir_all(&target);
    let alias_parent = fixture.path.join("parent-alias");
    std::os::unix::fs::symlink(parent, &alias_parent).expect("parent alias");
    let alias = alias_parent.join(target.file_name().expect("target name"));
    let alias_text = alias.to_str().expect("UTF-8 alias");
    let added = git_engine::add_worktree_with_placement(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        alias_text,
        FEATURE_BRANCH,
        git_engine::WorktreePlacement::UserChosenPath,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("absolute alias add");
    assert_eq!(added.worktree.path, target.to_str().expect("UTF-8 target"));
    let state = git_engine::get_worktree_state(repo_path(&fixture), alias_text)
        .expect("absolute alias state");
    assert_eq!(state.worktree.path, added.worktree.path);
    let removed = git_engine::remove_worktree(repo_path(&fixture), alias_text, 0)
        .expect("absolute alias remove");
    assert_eq!(removed.worktree.path, added.worktree.path);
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

#[test]
fn add_worktree_rejects_malformed_branch_reference_name() {
    let fixture = build_fixture("branch-reference-validation");
    let err = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        "feature..invalid",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("malformed branch reference name must be rejected");
    assert!(matches!(err, Error::Worktree { operation: "add", .. }));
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
const PRUNE_READ_ONLY_TEST: &str =
    "worktrees::prune_collects_a_stale_staging_directory_containing_read_only_directories";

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

#[cfg(unix)]
fn prune_read_only_scenario() {
    let fixture = build_fixture("prune-read-only");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        git_engine::remove_worktree_with(repo_path(&fixture), &added.worktree.path, 0, |_| {
            panic!("interrupt after recording and staging");
        })
    }));
    assert!(interrupted.is_err());
    let recovery = fixture.repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    let markers = std::fs::read_dir(&recovery)
        .expect("recovery directory must exist")
        .collect::<Result<Vec<_>, _>>()
        .expect("recovery markers must be readable");
    assert_eq!(markers.len(), 1);
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(markers[0].path()).expect("recovery marker must be readable"),
    )
    .expect("recovery marker must parse");
    let staged = PathBuf::from(record["staging"].as_str().expect("staging path must be recorded"));
    let locked = create_read_only_tree(&staged.join("stranded"));
    assert!(locked.is_dir());

    let result = git_engine::prune_worktrees(repo_path(&fixture)).expect("prune must collect");

    assert_eq!(result.staged_path_outcomes.len(), 1);
    assert_eq!(result.staged_path_outcomes[0].path, staged.to_str().expect("UTF-8 staging path"));
    assert_eq!(result.staged_path_outcomes[0].status, git_engine::StagedPathStatus::Completed);
    assert!(result.unrecovered_staged_paths.is_empty());
    assert!(!staged.exists());
    assert!(!recovery.exists());
    assert_eq!(staging_leftovers(&fixture), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn prune_collects_a_stale_staging_directory_containing_read_only_directories() {
    run_without_root(PRUNE_READ_ONLY_TEST, prune_read_only_scenario);
}

#[cfg(unix)]
fn create_depth_capped_tree(root: &Path) -> PathBuf {
    let deepest = (0..STAGED_TREE_DEPTH_CAP)
        .fold(root.to_path_buf(), |path, _| path.join(STAGED_TREE_DEPTH_COMPONENT));
    std::fs::create_dir_all(&deepest).expect("depth-capped tree must be created");
    let depth = deepest.strip_prefix(root).expect("tree below root").components().count();
    assert_eq!(depth, STAGED_TREE_DEPTH_CAP);
    deepest
}

#[cfg(unix)]
fn add_stale_registration(fixture: &Fixture) -> String {
    git_engine::add_worktree(
        repo_path(fixture),
        PRUNABLE_WORKTREE_NAME,
        PRUNABLE_WORKTREE_PATH,
        PRUNABLE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("stale registration worktree must be created");
    let checkout = worktree_path(fixture, PRUNABLE_WORKTREE_PATH);
    std::fs::remove_dir_all(&checkout).expect("stale registration checkout must be removable");
    checkout.to_string_lossy().into_owned()
}

#[cfg(unix)]
fn assert_depth_capped_entry_needs_attention(
    result: &git_engine::WorktreePruneResult,
    removal: &RecordedRemoval,
) {
    assert!(result.cleanup_recovery.is_empty(), "{result:?}");
    let marker = removal.marker.to_string_lossy().into_owned();
    let capped = result
        .staged_path_outcomes
        .iter()
        .filter(|staged| staged.reason == Some(git_engine::StagedPathReason::StagedTreeDepth))
        .collect::<Vec<_>>();
    assert_eq!(capped.len(), EXPECTED_DEPTH_CAPPED_COUNT, "{result:?}");
    assert_eq!(capped[0].path, marker, "{result:?}");
    assert_eq!(capped[0].status, git_engine::StagedPathStatus::RequiresAttention, "{result:?}");
    assert!(result.unrecovered_staged_paths.contains(&marker), "{result:?}");
    assert!(result.recovered_staged_paths.is_empty(), "{result:?}");
}

#[cfg(unix)]
fn assert_prune_reports_depth_capped_entry_and_carries_on(
    fixture: &Fixture,
    removal: &RecordedRemoval,
    deepest: &Path,
    stale_checkout: &str,
) {
    let first = git_engine::prune_worktrees(repo_path(fixture))
        .expect("a depth-capped staged checkout must not fail the whole prune");
    assert!(first.pruned_registrations.len() >= EXPECTED_PRUNED_WORKTREE_COUNT, "{first:?}");
    assert!(
        first.pruned_registrations.iter().any(|pruned| pruned.path == stale_checkout),
        "{first:?}"
    );
    assert_depth_capped_entry_needs_attention(&first, removal);
    assert!(deepest.is_dir());
    assert!(removal.marker.is_file());

    let second = git_engine::prune_worktrees(repo_path(fixture))
        .expect("a second prune must behave the same");
    assert_depth_capped_entry_needs_attention(&second, removal);
    assert!(deepest.is_dir());
    assert!(removal.marker.is_file());
}

#[cfg(unix)]
#[test]
fn remove_worktree_refuses_a_staged_tree_at_the_depth_cap_naming_the_depth() {
    let fixture = build_fixture("remove-depth-cap");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = PathBuf::from(&added.worktree.path);
    let deepest = create_depth_capped_tree(&checkout);

    let Err(error) = git_engine::remove_worktree(repo_path(&fixture), &added.worktree.path, 0)
    else {
        panic!("a tree at the depth cap must be refused");
    };

    let Error::WorktreeStagedDeletionFailed { staging_path, detail, cause } = &error else {
        panic!("expected a staged deletion refusal, got {error:?}");
    };
    assert_eq!(*cause, shared_errors::StagedDeletionCause::StagedTreeDepth);
    assert!(detail.contains(STAGED_TREE_DEPTH_DETAIL_TEXT), "{detail}");
    assert!(!detail.contains(MERGE_CLEANUP_WORDING), "{detail}");
    assert!(staging_path.starts_with(checkout.parent().expect("checkout parent")), "{error:?}");
    let relative = deepest.strip_prefix(&checkout).expect("tree below checkout");
    assert!(staging_path.join(relative).is_dir());
}

#[cfg(unix)]
fn assert_depth_cap_refused_before_dirty_counts(fixture: &Fixture, checkout: &Path) {
    let Err(error) = git_engine::remove_worktree(
        repo_path(fixture),
        checkout.to_str().expect("checkout path must be utf8"),
        0,
    ) else {
        panic!("a tree at the depth cap must be refused");
    };
    let Error::WorktreeStagedDeletionFailed { cause, .. } = &error else {
        panic!("expected a staged deletion refusal, got {error:?}");
    };
    assert_eq!(*cause, shared_errors::StagedDeletionCause::StagedTreeDepth);
}

#[cfg(unix)]
#[test]
fn remove_worktree_refuses_a_modified_checkout_at_the_depth_cap_before_counting_dirt() {
    let fixture = build_fixture("remove-depth-cap-modified");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = PathBuf::from(&added.worktree.path);
    std::fs::write(checkout.join("README.md"), "modified").expect("tracked file must be modified");
    create_depth_capped_tree(&checkout);

    assert_depth_cap_refused_before_dirty_counts(&fixture, &checkout);
}

#[cfg(unix)]
#[test]
fn remove_worktree_refuses_a_file_at_the_depth_cap_inside_a_shallower_directory() {
    let fixture = build_fixture("remove-depth-cap-file");
    let added = git_engine::add_worktree(
        repo_path(&fixture),
        FEATURE_WORKTREE_NAME,
        FEATURE_WORKTREE_PATH,
        FEATURE_BRANCH,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("worktree must be created");
    let checkout = PathBuf::from(&added.worktree.path);
    std::fs::write(checkout.join("README.md"), "modified").expect("tracked file must be modified");
    let shallow = (0..STAGED_TREE_DEPTH_CAP - 1)
        .fold(checkout.clone(), |path, _| path.join(STAGED_TREE_DEPTH_COMPONENT));
    std::fs::create_dir_all(&shallow).expect("shallow tree must be created");
    let file = shallow.join(STAGED_TREE_DEPTH_FILE);
    std::fs::write(&file, "deep").expect("deep file must be written");
    let depth = file.strip_prefix(&checkout).expect("file below checkout").components().count();
    assert_eq!(depth, STAGED_TREE_DEPTH_CAP);

    assert_depth_cap_refused_before_dirty_counts(&fixture, &checkout);
}

#[cfg(unix)]
#[test]
fn prune_reports_a_recorded_staged_checkout_at_the_depth_cap_and_carries_on() {
    let fixture = build_fixture("recorded-removal-depth-cap");
    let removal = recorded_removal(&fixture);
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    let deepest = create_depth_capped_tree(&staged);
    let stale_checkout = add_stale_registration(&fixture);

    assert_prune_reports_depth_capped_entry_and_carries_on(
        &fixture,
        &removal,
        &deepest,
        &stale_checkout,
    );
}

#[cfg(unix)]
#[test]
fn prune_reports_a_provenance_staged_checkout_at_the_depth_cap_and_carries_on() {
    let fixture = build_fixture("provenance-removal-depth-cap");
    let outside = tempfile::tempdir().expect("outside parent must be created");
    let checkout = outside.path().join(FEATURE_WORKTREE_PATH);
    let removal = recorded_removal_at(&fixture, checkout.to_str().unwrap());
    let token = removal.staging.file_name().unwrap().to_str().unwrap();
    std::fs::write(removal.staging.join(REMOVAL_PROVENANCE_FILE), token)
        .expect("staging provenance must be written");
    let provenance = serde_json::json!({
        "repository_identity": fixture.repo.commondir().canonicalize().unwrap(),
        "original_checkout": removal.checkout,
        "admin": removal.admin,
        "staging_directory": removal.staging,
        "token": token,
    });
    std::fs::write(&removal.marker, serde_json::to_vec(&provenance).unwrap())
        .expect("provenance marker must be written");
    let staged = removal.staging.join(STAGED_CHECKOUT_DIRECTORY);
    std::fs::rename(&removal.checkout, &staged).expect("checkout must be staged");
    std::fs::remove_dir_all(&removal.admin).expect("admin must be deleted");
    let deepest = create_depth_capped_tree(&staged);
    let stale_checkout = add_stale_registration(&fixture);

    assert_prune_reports_depth_capped_entry_and_carries_on(
        &fixture,
        &removal,
        &deepest,
        &stale_checkout,
    );
}
