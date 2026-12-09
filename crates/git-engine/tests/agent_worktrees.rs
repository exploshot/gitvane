use std::path::PathBuf;

use git2::{Repository, Signature};
use shared_errors::{AgentRunError, Error, InvalidRequestSite};
use shared_types::{AgentRunId, WorktreeId, WorktreeLockRequest};
use tempfile::TempDir;

#[cfg(unix)]
use crate::common::script_fixture;

const RUN_ID_BYTES: [u8; 16] = [11; 16];
const OTHER_RUN_ID_BYTES: [u8; 16] = [44; 16];
const FIRST_WORKTREE_ID_BYTES: [u8; 16] = [22; 16];
const SECOND_WORKTREE_ID_BYTES: [u8; 16] = [33; 16];
const INITIAL_FILE: &str = "README.md";
const DIRTY_FILE: &str = "agent-output.txt";
const IGNORED_FILE: &str = "ignored-output.txt";
const INITIAL_CONTENT: &str = "initial\n";
const DIRTY_CONTENT: &str = "dirty\n";
const FILTERED_FILE: &str = "payload.bin";
const NESTED_FILTERED_FILE: &str = "nested/payload.bin";
const NESTED_ATTRIBUTES_FILE: &str = "nested/.gitattributes";
const INFO_ATTRIBUTES_FILE: &str = "info/attributes";
const GLOBAL_ATTRIBUTES_FILE: &str = "global-attributes";
const ROOT_FILTER_ATTRIBUTES: &str = "nested/*.bin filter=fixture\n";
const NESTED_FILTER_ATTRIBUTES: &str = "*.bin filter=fixture\n";
const GLOBAL_ATTRIBUTES_CONFIG: &str = "core.attributesFile";
const FILTER_SMUDGE_COMMAND: &str = "cat";
const SINGLE_FILTERED_PATH_COUNT: usize = 1;
const SECOND_FILTERED_FILE: &str = "other.bin";
const LFS_FILTERED_FILE: &str = "pointer.lfs";
const FILTERED_CONTENT: &str = "payload\n";
const FILTER_ATTRIBUTES: &str = "*.bin filter=fixture\n*.lfs filter=lfs\n";
const FILTER_SMUDGE_CONFIG: &str = "filter.fixture.smudge";
const FILTER_PROCESS_CONFIG: &str = "filter.lfs.process";
const FILTER_PROCESS_COMMAND: &str = "git-lfs filter-process";
const FIXTURE_DRIVER: &str = "fixture";
const LFS_DRIVER: &str = "lfs";
const FILTERED_PATH_COUNT: usize = 2;
const FILTER_SCRIPT: &str = "smudge.sh";
const OUTSIDE_MARKER: &str = "outside-marker";
const GITLINK_FILE: &str = ".git";
const HIDDEN_GITLINK_FILE: &str = "gitlink-hidden";
const ADMIN_WORKTREES_DIRECTORY: &str = "worktrees";
const ADMIN_MARKER_FILE: &str = "gitvane-agent-run";
const GIT_DIRECTORY: &str = ".git";
const CHECKOUT_DIRECTORY: &str = "checkout";
const INITIAL_COMMIT_MESSAGE: &str = "initial";
const ADD_OPERATION: &str = "add";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const OVERSIZED_PATH_BYTES: usize = 4097;
#[cfg(unix)]
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
#[cfg(unix)]
const GROUP_WRITABLE_MODE: u32 = 0o770;
#[cfg(unix)]
const VALIDATE_ROOT_OPERATION: &str = "validate_agent_worktree_root";
#[cfg(unix)]
const NOT_REAL_DIRECTORY: &str = "not a real directory";
#[cfg(unix)]
const WRITABLE_BY_OTHERS: &str = "writable by group or others";
#[cfg(unix)]
const IDENTITY_PATH_MISMATCH: &str = "identity path does not match run directory";

struct Fixture {
    _root: TempDir,
    repo_path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::new_unborn();
        fixture.commit_initial();
        fixture
    }

    fn new_unborn() -> Self {
        let root = tempfile::tempdir().expect("temporary root must exist");
        let repo_path = root.path().join("repo");
        Repository::init(&repo_path).expect("repository must initialize");
        Self { _root: root, repo_path }
    }

    fn commit_initial(&self) {
        let repo = Repository::open(&self.repo_path).expect("repository must open");
        std::fs::write(self.repo_path.join(INITIAL_FILE), INITIAL_CONTENT)
            .expect("initial file must be written");
        let mut index = repo.index().expect("index must open");
        index.add_path(std::path::Path::new(INITIAL_FILE)).expect("file must stage");
        index.write().expect("index must write");
        let tree_id = index.write_tree().expect("tree must write");
        let tree = repo.find_tree(tree_id).expect("tree must be found");
        let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature must construct");
        repo.commit(Some("HEAD"), &author, &author, INITIAL_COMMIT_MESSAGE, &tree, &[])
            .expect("initial commit must be created");
    }

    fn repo(&self) -> &str {
        self.repo_path.to_str().expect("repository path must be UTF-8")
    }

    fn agent_root(&self) -> PathBuf {
        self.repo_path.join(GIT_DIRECTORY).join(git_engine::AGENT_WORKTREE_DIRECTORY)
    }
}

#[cfg(unix)]
#[test]
fn failed_create_without_head_removes_run_directory_for_retry() {
    let fixture = Fixture::new_unborn();
    let run_path =
        git_engine::agent_worktree_path(fixture.repo(), run_id()).expect("derived run directory");
    assert!(matches!(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id()),
        Err(Error::Git { operation: ADD_OPERATION, .. })
    ));
    assert!(!run_path.exists());
    fixture.commit_initial();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("create must succeed after the first commit");
    assert_eq!(identity.canonical_path, run_path.join(CHECKOUT_DIRECTORY));
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes(RUN_ID_BYTES)
}

fn first_worktree_id() -> WorktreeId {
    WorktreeId::from_bytes(FIRST_WORKTREE_ID_BYTES)
}

fn assert_changed(error: Error) {
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }));
}

#[test]
fn committed_author_head_requires_a_clean_descendant_and_can_be_repositioned() {
    let fixture = Fixture::new();
    let base = Repository::open(fixture.repo())
        .expect("repository opens")
        .head()
        .expect("head exists")
        .target()
        .expect("head target")
        .to_string();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("agent worktree opens");
    assert!(git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base).is_err());
    std::fs::write(identity.canonical_path.join(DIRTY_FILE), DIRTY_CONTENT)
        .expect("worktree changes");
    assert!(git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base).is_err());
    let repo = Repository::open(&identity.canonical_path).expect("worktree opens");
    let mut index = repo.index().expect("index opens");
    index.add_path(std::path::Path::new(DIRTY_FILE)).expect("file stages");
    index.write().expect("index writes");
    let tree_id = index.write_tree().expect("tree writes");
    let tree = repo.find_tree(tree_id).expect("tree opens");
    let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature constructs");
    let parent =
        repo.find_commit(git2::Oid::from_str(&base).expect("base parses")).expect("parent opens");
    let head = repo
        .commit(Some("HEAD"), &author, &author, "agent change", &tree, &[&parent])
        .expect("agent commit succeeds");
    assert_eq!(
        git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base)
            .expect("clean descendant is publishable"),
        head.to_string()
    );
    let metadata = git_engine::repository_metadata(fixture.repo()).expect("repository metadata");
    let bound_head = git_engine::with_repository_binding(&fixture.repo_path, &metadata, || {
        git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base)
    })
    .expect("bound clean descendant is publishable");
    assert_eq!(bound_head, head.to_string());
    git_engine::with_repository_binding(&fixture.repo_path, &metadata, || {
        git_engine::position_agent_worktree(fixture.repo(), &identity, &base)
    })
    .expect("bound clean worktree repositions");
    assert!(git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base).is_err());
    let current = repo.head().expect("head exists").peel_to_commit().expect("head commit");
    let empty_tree = current.tree().expect("base tree opens");
    repo.commit(Some("HEAD"), &author, &author, "empty change", &empty_tree, &[&current])
        .expect("empty commit succeeds");
    assert!(git_engine::committed_agent_worktree_head(fixture.repo(), &identity, &base).is_err());
}

#[cfg(unix)]
fn assert_root_refused(error: Error, path: &std::path::Path, reason: &'static str) {
    assert!(matches!(
        error,
        Error::Repo { operation, path: Some(actual), detail }
            if operation == VALIDATE_ROOT_OPERATION
                && actual == path
                && detail == format!("{}: {reason}", path.display())
    ));
}

#[test]
fn agent_worktree_create_identify_inspect_and_remove() {
    let fixture = Fixture::new();
    let initial_count =
        git_engine::list_worktrees(fixture.repo()).expect("initial worktrees must list").len();
    assert!(initial_count > 0);
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("run worktree must be created");
    assert_eq!(
        identity.canonical_path,
        fixture.agent_root().join(run_id().to_hex()).join(CHECKOUT_DIRECTORY)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = std::fs::metadata(fixture.agent_root())
            .expect("agent root metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, PRIVATE_DIRECTORY_MODE);
    }
    assert_eq!(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id(),)
            .expect("same identity must be idempotent"),
        identity
    );
    assert_changed(
        git_engine::create_agent_worktree(
            fixture.repo(),
            run_id(),
            WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
        )
        .expect_err("different identity must not reuse the run path"),
    );
    let records = git_engine::list_worktrees(fixture.repo()).expect("worktrees must list");
    assert_eq!(records.len(), initial_count + 1);
    assert_eq!(
        git_engine::identify_agent_worktree(fixture.repo(), run_id())
            .expect("run worktree must be identified"),
        identity
    );
    let inspection = git_engine::inspect_agent_worktree(fixture.repo(), &identity)
        .expect("run worktree must inspect");
    assert!(inspection.identity_matches);
    assert!(!inspection.dirty);
    assert!(!inspection.locked);
    git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
        .expect("clean run worktree must remove");
    let records = git_engine::list_worktrees(fixture.repo()).expect("worktrees must list");
    assert_eq!(records.len(), initial_count);
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
    assert_changed(
        git_engine::identify_agent_worktree(fixture.repo(), run_id())
            .expect_err("removed run worktree must be unavailable"),
    );
}

#[cfg(unix)]
#[test]
fn agent_worktree_checkout_never_runs_host_smudge_filter() {
    let fixture = Fixture::new();
    let repository = Repository::open(&fixture.repo_path).expect("repository opens");
    std::fs::write(fixture.repo_path.join(".gitattributes"), FILTER_ATTRIBUTES)
        .expect("attributes are writable");
    std::fs::write(fixture.repo_path.join(FILTERED_FILE), FILTERED_CONTENT)
        .expect("payload is writable");
    std::fs::write(fixture.repo_path.join(SECOND_FILTERED_FILE), FILTERED_CONTENT)
        .expect("second payload is writable");
    std::fs::write(fixture.repo_path.join(LFS_FILTERED_FILE), FILTERED_CONTENT)
        .expect("LFS payload is writable");
    let mut index = repository.index().expect("index opens");
    index.add_path(std::path::Path::new(".gitattributes")).expect("attributes stage");
    index.add_path(std::path::Path::new(FILTERED_FILE)).expect("payload stages");
    index.add_path(std::path::Path::new(SECOND_FILTERED_FILE)).expect("second payload stages");
    index.add_path(std::path::Path::new(LFS_FILTERED_FILE)).expect("LFS payload stages");
    index.write().expect("index writes");
    let tree = repository.find_tree(index.write_tree().expect("tree writes")).expect("tree opens");
    let signature = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature");
    let previous = repository.head().expect("head exists").peel_to_commit().expect("commit");
    repository
        .commit(Some("HEAD"), &signature, &signature, INITIAL_COMMIT_MESSAGE, &tree, &[&previous])
        .expect("filtered commit writes");
    let marker = fixture.repo_path.join(OUTSIDE_MARKER);
    let script = fixture.repo_path.join(FILTER_SCRIPT);
    script_fixture::write_executable(
        &script,
        &format!("#!/bin/sh\nprintf ran > '{}'\ncat\n", marker.display()),
    );
    repository
        .config()
        .expect("config opens")
        .set_str(FILTER_SMUDGE_CONFIG, script.to_str().expect("script path"))
        .expect("smudge config writes");
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("agent worktree is created");
    repository
        .config()
        .expect("config opens")
        .set_str(FILTER_PROCESS_CONFIG, FILTER_PROCESS_COMMAND)
        .expect("process config writes");
    assert_eq!(
        std::fs::read_to_string(identity.canonical_path.join(FILTERED_FILE))
            .expect("payload is checked out"),
        FILTERED_CONTENT,
    );
    let error = git_engine::refuse_filtered_agent_worktree(&identity.canonical_path)
        .expect_err("smudge filter must refuse microVM launch");
    assert!(matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count }
        } if driver == FIXTURE_DRIVER && path_count == FILTERED_PATH_COUNT
    ));
    repository
        .config()
        .expect("config opens")
        .remove(FILTER_SMUDGE_CONFIG)
        .expect("smudge config removes");
    let error = git_engine::refuse_filtered_agent_worktree(&identity.canonical_path)
        .expect_err("process filter must refuse microVM launch");
    assert!(matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count }
        } if driver == LFS_DRIVER && path_count > 0
    ));
    repository
        .config()
        .expect("config opens")
        .remove(FILTER_PROCESS_CONFIG)
        .expect("process config removes");
    git_engine::refuse_filtered_agent_worktree(&identity.canonical_path)
        .expect("unconfigured filters must allow launch");
    assert!(!marker.exists(), "smudge filter ran on the host");
}

fn configured_nested_filter_worktree() -> (Fixture, git_engine::AgentWorktreeIdentity) {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("agent worktree is created");
    let nested_path = identity.canonical_path.join(NESTED_FILTERED_FILE);
    std::fs::create_dir_all(nested_path.parent().expect("nested parent"))
        .expect("nested directory is created");
    std::fs::write(&nested_path, FILTERED_CONTENT).expect("nested payload is written");
    let repository = Repository::open(&identity.canonical_path).expect("worktree opens");
    let mut index = repository.index().expect("index opens");
    index.add_path(std::path::Path::new(NESTED_FILTERED_FILE)).expect("payload stages");
    index.write().expect("index writes");
    repository
        .config()
        .expect("config opens")
        .set_str(FILTER_SMUDGE_CONFIG, FILTER_SMUDGE_COMMAND)
        .expect("smudge configuration writes");
    (fixture, identity)
}

fn assert_nested_filter_refused(identity: &git_engine::AgentWorktreeIdentity) {
    let error = git_engine::refuse_filtered_agent_worktree(&identity.canonical_path)
        .expect_err("configured filter must refuse launch");
    assert!(matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count }
        } if driver == FIXTURE_DRIVER && path_count == SINGLE_FILTERED_PATH_COUNT
    ));
}

#[test]
fn nested_gitattributes_refuse_filtered_agent_worktree() {
    let (_fixture, identity) = configured_nested_filter_worktree();
    std::fs::write(identity.canonical_path.join(NESTED_ATTRIBUTES_FILE), NESTED_FILTER_ATTRIBUTES)
        .expect("nested attributes are written");
    assert_nested_filter_refused(&identity);
}

#[test]
fn info_attributes_refuse_filtered_agent_worktree() {
    let (_fixture, identity) = configured_nested_filter_worktree();
    let repository = Repository::open(&identity.canonical_path).expect("worktree opens");
    let attributes_path = repository.commondir().join(INFO_ATTRIBUTES_FILE);
    std::fs::create_dir_all(attributes_path.parent().expect("info parent"))
        .expect("info directory is created");
    std::fs::write(attributes_path, ROOT_FILTER_ATTRIBUTES).expect("info attributes are written");
    assert_nested_filter_refused(&identity);
}

#[test]
fn core_attributes_file_refuses_filtered_agent_worktree() {
    let (fixture, identity) = configured_nested_filter_worktree();
    let attributes_path = fixture._root.path().join(GLOBAL_ATTRIBUTES_FILE);
    std::fs::write(&attributes_path, ROOT_FILTER_ATTRIBUTES)
        .expect("global attributes are written");
    let repository = Repository::open(&identity.canonical_path).expect("worktree opens");
    repository
        .config()
        .expect("config opens")
        .set_str(GLOBAL_ATTRIBUTES_CONFIG, attributes_path.to_str().expect("attributes path"))
        .expect("global attributes configuration writes");
    assert_nested_filter_refused(&identity);
}

#[test]
fn agent_checkout_is_created_below_the_derived_run_directory() {
    let fixture = Fixture::new();
    let run_path =
        git_engine::agent_worktree_path(fixture.repo(), run_id()).expect("derived run directory");
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("real worktree add must succeed");
    assert_eq!(identity.canonical_path, run_path.join(CHECKOUT_DIRECTORY));
    assert!(run_path.is_dir());
    assert!(identity.canonical_path.join(INITIAL_FILE).is_file());
    let repo = Repository::open(&identity.canonical_path).expect("created checkout must open");
    assert!(repo.is_worktree());
    git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
        .expect("created checkout must remove");
    assert!(!run_path.exists());
}

#[test]
fn agent_worktree_reused_path_has_new_identity() {
    let fixture = Fixture::new();
    let old = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("first worktree must be created");
    git_engine::remove_clean_agent_worktree(fixture.repo(), &old)
        .expect("first worktree must be removed");
    let new = git_engine::create_agent_worktree(
        fixture.repo(),
        run_id(),
        WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
    )
    .expect("replacement worktree must be created");
    assert_eq!(old.canonical_path, new.canonical_path);
    assert_ne!(old.admin_identity, new.admin_identity);
    assert_changed(
        git_engine::inspect_agent_worktree(fixture.repo(), &old)
            .expect_err("old identity must not attach to replacement"),
    );
    assert_eq!(
        git_engine::identify_agent_worktree(fixture.repo(), run_id())
            .expect("replacement worktree must identify"),
        new
    );
}

#[test]
fn dirty_agent_worktree_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    std::fs::write(identity.canonical_path.join(DIRTY_FILE), DIRTY_CONTENT)
        .expect("dirty file must be written");
    let inspection = git_engine::inspect_agent_worktree(fixture.repo(), &identity)
        .expect("dirty worktree must inspect");
    assert!(inspection.dirty);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity),
        Err(Error::WorktreeRemoveDirty { .. })
    ));
    assert!(identity.canonical_path.join(DIRTY_FILE).exists());
}

#[test]
fn ignored_agent_output_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    let repo = Repository::open(fixture.repo()).expect("repository must open");
    std::fs::write(repo.path().join("info").join("exclude"), IGNORED_FILE)
        .expect("exclude must be written");
    std::fs::write(identity.canonical_path.join(IGNORED_FILE), DIRTY_CONTENT)
        .expect("ignored output must be written");
    let inspection = git_engine::inspect_agent_worktree(fixture.repo(), &identity)
        .expect("ignored output must inspect");
    assert!(inspection.dirty);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity),
        Err(Error::WorktreeRemoveDirty { .. })
    ));
    assert!(identity.canonical_path.join(IGNORED_FILE).exists());
}

#[test]
fn locked_agent_worktree_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    git_engine::set_worktree_lock(
        fixture.repo(),
        &WorktreeLockRequest {
            worktree_path: identity.canonical_path.to_str().unwrap().to_owned(),
            locked: true,
            reason: None,
        },
    )
    .expect("worktree must lock");
    let inspection = git_engine::inspect_agent_worktree(fixture.repo(), &identity)
        .expect("locked worktree must inspect");
    assert!(inspection.locked);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity),
        Err(Error::WorktreeRemoveLocked { .. })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}

#[cfg(unix)]
#[test]
fn clean_agent_removal_ignores_unrelated_invalid_registration() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("agent worktree must be created");
    let unrelated = fixture
        .repo_path
        .join(GIT_DIRECTORY)
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(OsStr::from_bytes(b"\xff"));
    std::fs::create_dir(&unrelated).expect("incomplete registration must exist");
    git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
        .expect("unrelated registration must not block cleanup");
    assert!(!identity.canonical_path.exists());
    assert!(unrelated.is_dir());
}

#[cfg(unix)]
#[test]
fn vanished_agent_worktree_is_typed_unavailable() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    std::fs::remove_dir_all(&identity.canonical_path)
        .expect("worktree directory must be removed externally");
    assert_root_refused(
        git_engine::inspect_agent_worktree(fixture.repo(), &identity)
            .expect_err("vanished worktree must be unavailable"),
        &identity.canonical_path,
        NOT_REAL_DIRECTORY,
    );
    assert_root_refused(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
            .expect_err("vanished worktree must not be removed as clean"),
        &identity.canonical_path,
        NOT_REAL_DIRECTORY,
    );
}

#[test]
fn active_checkout_removal_is_refused() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree");
    let active_repo = identity.canonical_path.to_str().expect("worktree path");
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(active_repo, &identity),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentWorktreeRequest
            }
        })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
}

#[test]
fn unopenable_agent_worktree_is_typed_unavailable() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    std::fs::rename(
        identity.canonical_path.join(GITLINK_FILE),
        identity.canonical_path.join(HIDDEN_GITLINK_FILE),
    )
    .expect("Git link must move");
    assert_changed(
        git_engine::inspect_agent_worktree(fixture.repo(), &identity)
            .expect_err("unopenable worktree must be unavailable"),
    );
}

#[cfg(unix)]
#[test]
fn symlinked_admin_marker_is_refused_without_reading_target() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    let marker = fixture
        .repo_path
        .join(GIT_DIRECTORY)
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(&identity.admin_identity)
        .join(ADMIN_MARKER_FILE);
    let outside = fixture._root.path().join("outside-marker");
    std::fs::write(&outside, "outside").expect("outside marker must be written");
    std::fs::remove_file(&marker).expect("marker must be removed");
    std::os::unix::fs::symlink(&outside, &marker).expect("marker symlink must be created");
    assert_changed(
        git_engine::inspect_agent_worktree(fixture.repo(), &identity)
            .expect_err("symlinked marker must be refused"),
    );
    assert_eq!(std::fs::read_to_string(outside).expect("outside marker"), "outside");
}

#[cfg(unix)]
#[test]
fn run_directory_swapped_for_symlink_before_remove_is_refused() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree");
    let displaced = fixture.agent_root().join("displaced-run");
    let run_path = identity.canonical_path.parent().expect("run directory");
    std::fs::rename(run_path, &displaced).expect("displace run");
    std::os::unix::fs::symlink(&displaced, run_path).expect("symlink run");
    assert_root_refused(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
            .expect_err("symlinked run must be refused"),
        run_path,
        NOT_REAL_DIRECTORY,
    );
    assert!(displaced.join(CHECKOUT_DIRECTORY).join(INITIAL_FILE).exists());
}

#[cfg(unix)]
#[test]
fn run_directory_swapped_for_directory_before_remove_is_refused() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree");
    let displaced = fixture.agent_root().join("displaced-run");
    let run_path = identity.canonical_path.parent().expect("run directory");
    std::fs::rename(run_path, &displaced).expect("displace run");
    std::fs::create_dir(run_path).expect("replacement directory");
    assert_root_refused(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &identity)
            .expect_err("replacement directory must be refused"),
        &identity.canonical_path,
        NOT_REAL_DIRECTORY,
    );
    assert!(displaced.join(CHECKOUT_DIRECTORY).join(INITIAL_FILE).exists());
    assert!(!identity.canonical_path.join(INITIAL_FILE).exists());
}

#[cfg(unix)]
#[test]
fn group_writable_agent_root_is_refused_on_create() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    std::fs::create_dir(fixture.agent_root()).expect("agent root");
    std::fs::set_permissions(
        fixture.agent_root(),
        std::fs::Permissions::from_mode(GROUP_WRITABLE_MODE),
    )
    .expect("group writable root");
    assert_root_refused(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
            .expect_err("group writable root must be refused"),
        &fixture.agent_root(),
        WRITABLE_BY_OTHERS,
    );
    assert!(!fixture.agent_root().join(run_id().to_hex()).exists());
}

#[cfg(unix)]
#[test]
fn symlinked_agent_root_is_refused_on_create() {
    let fixture = Fixture::new();
    let outside = fixture._root.path().join("outside");
    std::fs::create_dir(&outside).expect("outside directory");
    std::os::unix::fs::symlink(&outside, fixture.agent_root()).expect("agent root symlink");
    assert_root_refused(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
            .expect_err("symlinked root must be refused"),
        &fixture.agent_root(),
        NOT_REAL_DIRECTORY,
    );
    assert!(!outside.join(run_id().to_hex()).exists());
}

#[cfg(unix)]
#[test]
fn symlinked_run_directory_is_refused_on_create() {
    let fixture = Fixture::new();
    let outside = fixture._root.path().join("outside");
    std::fs::create_dir(fixture.agent_root()).expect("agent root");
    std::fs::create_dir(&outside).expect("outside directory");
    let run_path = fixture.agent_root().join(run_id().to_hex());
    std::os::unix::fs::symlink(&outside, &run_path).expect("run symlink");
    assert_root_refused(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
            .expect_err("symlinked run must be refused"),
        &run_path,
        NOT_REAL_DIRECTORY,
    );
    assert!(!outside.join(INITIAL_FILE).exists());
}

#[test]
#[cfg(unix)]
fn identity_for_another_run_is_refused_by_inspect_and_remove() {
    let fixture = Fixture::new();
    let first = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("first worktree");
    let other_run = AgentRunId::from_bytes(OTHER_RUN_ID_BYTES);
    let other = git_engine::create_agent_worktree(
        fixture.repo(),
        other_run,
        WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
    )
    .expect("other worktree");
    let mut forged = first.clone();
    forged.canonical_path = other.canonical_path.clone();
    assert_root_refused(
        git_engine::inspect_agent_worktree(fixture.repo(), &forged)
            .expect_err("other run path must not inspect"),
        &forged.canonical_path,
        IDENTITY_PATH_MISMATCH,
    );
    assert_root_refused(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &forged)
            .expect_err("other run path must not remove"),
        &forged.canonical_path,
        IDENTITY_PATH_MISMATCH,
    );
    assert!(first.canonical_path.join(INITIAL_FILE).exists());
    assert!(other.canonical_path.join(INITIAL_FILE).exists());
}

#[test]
#[cfg(unix)]
fn arbitrary_identity_path_is_refused_by_inspect_and_remove() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree");
    let mut forged = identity.clone();
    forged.canonical_path = fixture.repo_path.clone();
    assert_root_refused(
        git_engine::inspect_agent_worktree(fixture.repo(), &forged)
            .expect_err("arbitrary path must not inspect"),
        &forged.canonical_path,
        IDENTITY_PATH_MISMATCH,
    );
    assert_root_refused(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &forged)
            .expect_err("arbitrary path must not remove"),
        &forged.canonical_path,
        IDENTITY_PATH_MISMATCH,
    );
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
}

#[test]
fn invalid_repo_path_and_admin_identity_are_refused() {
    let fixture = Fixture::new();
    let oversized = format!("/{}", "x".repeat(OVERSIZED_PATH_BYTES));
    let traversal_repo = fixture.repo_path.join("..").join("repo");
    assert!(matches!(
        git_engine::create_agent_worktree(
            traversal_repo.to_str().expect("traversal path"),
            run_id(),
            first_worktree_id(),
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentWorktreeRequest
            }
        })
    ));
    assert!(matches!(
        git_engine::create_agent_worktree(&oversized, run_id(), first_worktree_id()),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentWorktreeRequest
            }
        })
    ));
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree");
    let mut malformed = identity.clone();
    malformed.admin_identity.push('x');
    assert!(matches!(
        git_engine::inspect_agent_worktree(fixture.repo(), &malformed),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentWorktreeRequest
            }
        })
    ));
}
#[test]
fn private_builder_worktree_stays_within_temporary_repository() {
    let root = tempfile::tempdir().expect("private root");
    let (checkout, identity) =
        git_engine::create_private_builder_worktree(root.path(), run_id(), first_worktree_id())
            .expect("builder worktree");
    assert!(checkout.starts_with(root.path()));
    assert!(identity.canonical_path.starts_with(root.path()));
    let checkout_text = checkout.to_str().expect("checkout path");
    let inspected =
        git_engine::inspect_agent_worktree(checkout_text, &identity).expect("worktree identity");
    assert!(inspected.identity_matches);
}

#[test]
fn relative_gitdir_of_vanished_agent_worktree_is_typed_registered() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id())
        .expect("worktree must be created");
    let run_directory = identity.canonical_path.parent().expect("run directory");
    std::fs::remove_dir_all(run_directory).expect("run directory must vanish");
    let admin =
        std::fs::read_dir(fixture.repo_path.join(GIT_DIRECTORY).join(ADMIN_WORKTREES_DIRECTORY))
            .expect("admin directory must list")
            .next()
            .expect("one registration must exist")
            .expect("registration entry must read")
            .path();
    let relative = std::path::Path::new("..")
        .join("..")
        .join(git_engine::AGENT_WORKTREE_DIRECTORY)
        .join(run_id().to_hex())
        .join(CHECKOUT_DIRECTORY)
        .join(GITLINK_FILE);
    std::fs::write(admin.join("gitdir"), format!("{}\n", relative.display()))
        .expect("relative gitdir must be written");
    assert!(matches!(
        git_engine::create_agent_worktree(fixture.repo(), run_id(), first_worktree_id()),
        Err(Error::WorktreePathRegistered {
            operation: ADD_OPERATION,
            state: shared_errors::WorktreePathState::Missing,
            ..
        })
    ));
}
