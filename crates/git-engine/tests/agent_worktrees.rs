use std::path::PathBuf;

use git2::{Repository, Signature};
use shared_errors::{AgentRunError, Error};
use shared_types::{AgentRunId, WorktreeId, WorktreeLockRequest};
use tempfile::TempDir;

const RUN_ID_BYTES: [u8; 16] = [11; 16];
const OTHER_RUN_ID_BYTES: [u8; 16] = [44; 16];
const FIRST_WORKTREE_ID_BYTES: [u8; 16] = [22; 16];
const SECOND_WORKTREE_ID_BYTES: [u8; 16] = [33; 16];
const INITIAL_FILE: &str = "README.md";
const DIRTY_FILE: &str = "agent-output.txt";
const IGNORED_FILE: &str = "ignored-output.txt";
const INITIAL_CONTENT: &str = "initial\n";
const DIRTY_CONTENT: &str = "dirty\n";
const GITLINK_FILE: &str = ".git";
const HIDDEN_GITLINK_FILE: &str = "gitlink-hidden";
const ADMIN_WORKTREES_DIRECTORY: &str = "worktrees";
const ADMIN_MARKER_FILE: &str = "gitvane-agent-run";
const GIT_DIRECTORY: &str = ".git";
const INITIAL_COMMIT_MESSAGE: &str = "initial";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const OVERSIZED_PATH_BYTES: usize = 4097;

struct Fixture {
    _root: TempDir,
    repo_path: PathBuf,
    leased_root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary root must exist");
        let repo_path = root.path().join("repo");
        let leased_root = root.path().join("leased");
        std::fs::create_dir(&leased_root).expect("leased root must be created");
        let repo = Repository::init(&repo_path).expect("repository must initialize");
        std::fs::write(repo_path.join(INITIAL_FILE), INITIAL_CONTENT)
            .expect("initial file must be written");
        let mut index = repo.index().expect("index must open");
        index.add_path(std::path::Path::new(INITIAL_FILE)).expect("file must stage");
        index.write().expect("index must write");
        let tree_id = index.write_tree().expect("tree must write");
        let tree = repo.find_tree(tree_id).expect("tree must be found");
        let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature must construct");
        repo.commit(Some("HEAD"), &author, &author, INITIAL_COMMIT_MESSAGE, &tree, &[])
            .expect("initial commit must be created");
        Self { _root: root, repo_path, leased_root }
    }

    fn repo(&self) -> &str {
        self.repo_path.to_str().expect("repository path must be UTF-8")
    }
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
fn agent_worktree_create_identify_inspect_and_remove() {
    let fixture = Fixture::new();
    let initial_count =
        git_engine::list_worktrees(fixture.repo()).expect("initial worktrees must list").len();
    assert!(initial_count > 0);
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("run worktree must be created");
    assert_eq!(identity.canonical_path, fixture.leased_root.join(run_id().to_hex()));
    assert_eq!(
        git_engine::create_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id(),
            first_worktree_id(),
        )
        .expect("same identity must be idempotent"),
        identity
    );
    assert_changed(
        git_engine::create_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id(),
            WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
        )
        .expect_err("different identity must not reuse the run path"),
    );
    let records = git_engine::list_worktrees(fixture.repo()).expect("worktrees must list");
    assert_eq!(records.len(), initial_count + 1);
    assert_eq!(
        git_engine::identify_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id()
        )
        .expect("run worktree must be identified"),
        identity
    );
    let inspection = git_engine::inspect_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &identity,
    )
    .expect("run worktree must inspect");
    assert!(inspection.identity_matches);
    assert!(!inspection.dirty);
    assert!(!inspection.locked);
    git_engine::remove_clean_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &identity,
    )
    .expect("clean run worktree must remove");
    let records = git_engine::list_worktrees(fixture.repo()).expect("worktrees must list");
    assert_eq!(records.len(), initial_count);
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
    assert_changed(
        git_engine::identify_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id(),
        )
        .expect_err("removed run worktree must be unavailable"),
    );
}

#[test]
fn agent_worktree_reused_path_has_new_identity() {
    let fixture = Fixture::new();
    let old = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("first worktree must be created");
    git_engine::remove_clean_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &old,
    )
    .expect("first worktree must be removed");
    let new = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
    )
    .expect("replacement worktree must be created");
    assert_eq!(old.canonical_path, new.canonical_path);
    assert_ne!(old.admin_identity, new.admin_identity);
    assert_changed(
        git_engine::inspect_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &old,
        )
        .expect_err("old identity must not attach to replacement"),
    );
    assert_eq!(
        git_engine::identify_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id()
        )
        .expect("replacement worktree must identify"),
        new
    );
}

#[test]
fn dirty_agent_worktree_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    std::fs::write(identity.canonical_path.join(DIRTY_FILE), DIRTY_CONTENT)
        .expect("dirty file must be written");
    let inspection = git_engine::inspect_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &identity,
    )
    .expect("dirty worktree must inspect");
    assert!(inspection.dirty);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity
        ),
        Err(Error::WorktreeRemoveDirty { .. })
    ));
    assert!(identity.canonical_path.join(DIRTY_FILE).exists());
}

#[test]
fn ignored_agent_output_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    let repo = Repository::open(fixture.repo()).expect("repository must open");
    std::fs::write(repo.path().join("info").join("exclude"), IGNORED_FILE)
        .expect("exclude must be written");
    std::fs::write(identity.canonical_path.join(IGNORED_FILE), DIRTY_CONTENT)
        .expect("ignored output must be written");
    let inspection = git_engine::inspect_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &identity,
    )
    .expect("ignored output must inspect");
    assert!(inspection.dirty);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity
        ),
        Err(Error::WorktreeRemoveDirty { .. })
    ));
    assert!(identity.canonical_path.join(IGNORED_FILE).exists());
}

#[test]
fn locked_agent_worktree_is_retained() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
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
    let inspection = git_engine::inspect_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        &identity,
    )
    .expect("locked worktree must inspect");
    assert!(inspection.locked);
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity
        ),
        Err(Error::WorktreeRemoveLocked { .. })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}

#[test]
fn vanished_agent_worktree_is_typed_unavailable() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    std::fs::remove_dir_all(&identity.canonical_path)
        .expect("worktree directory must be removed externally");
    assert_changed(
        git_engine::inspect_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity,
        )
        .expect_err("vanished worktree must be unavailable"),
    );
    assert_changed(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity,
        )
        .expect_err("vanished worktree must not be removed as clean"),
    );
}

#[test]
fn unopenable_agent_worktree_is_typed_unavailable() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    std::fs::rename(
        identity.canonical_path.join(GITLINK_FILE),
        identity.canonical_path.join(HIDDEN_GITLINK_FILE),
    )
    .expect("Git link must move");
    assert_changed(
        git_engine::inspect_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity,
        )
        .expect_err("unopenable worktree must be unavailable"),
    );
}

#[cfg(unix)]
#[test]
fn symlinked_admin_marker_is_refused_without_reading_target() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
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
        git_engine::inspect_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity,
        )
        .expect_err("symlinked marker must be refused"),
    );
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "outside");
}

#[cfg(unix)]
#[test]
fn replaced_leased_root_is_refused_before_removal() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    let moved = fixture._root.path().join("leased-moved");
    std::fs::rename(&fixture.leased_root.join(run_id().to_hex()), &moved)
        .expect("leased root must move");
    std::os::unix::fs::symlink(&fixture.repo_path, &fixture.leased_root)
        .expect("replacement root symlink must be created");
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &identity
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
    assert!(moved.join(run_id().to_hex()).join(INITIAL_FILE).exists());
}

#[cfg(unix)]
#[test]
fn root_swap_to_symlink_before_create_is_refused() {
    let fixture = Fixture::new();
    let outside = fixture._root.path().join("outside");
    std::fs::create_dir(&outside).expect("outside directory");
    let moved = fixture._root.path().join("leased-moved");
    let lease_path = fixture.leased_root.join(run_id().to_hex());
    assert_changed(
        git_engine::create_agent_worktree_with_hook(
            fixture.repo(),
            &lease_path,
            run_id(),
            first_worktree_id(),
            || {
                std::fs::rename(&fixture.leased_root, &moved).expect("move leased root");
                std::os::unix::fs::symlink(&outside, &fixture.leased_root)
                    .expect("replace leased root");
            },
        )
        .expect_err("replaced root must be refused"),
    );
    assert!(!outside.join(run_id().to_hex()).exists());
    assert!(!moved.join(run_id().to_hex()).exists());
}

#[cfg(unix)]
#[test]
fn root_swap_to_directory_before_remove_is_refused() {
    let fixture = Fixture::new();
    let lease_path = fixture.leased_root.join(run_id().to_hex());
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &lease_path,
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree created");
    let moved = fixture._root.path().join("leased-moved");
    assert_changed(
        git_engine::remove_clean_agent_worktree_with_hook(
            fixture.repo(),
            &lease_path,
            &identity,
            || {
                std::fs::rename(&fixture.leased_root, &moved).expect("move leased root");
                std::fs::create_dir(&fixture.leased_root).expect("replace leased root");
            },
        )
        .expect_err("replaced root must be refused"),
    );
    assert!(moved.join(run_id().to_hex()).join(INITIAL_FILE).exists());
    assert!(!fixture.leased_root.join(run_id().to_hex()).exists());
}

#[test]
fn another_run_lease_path_is_refused() {
    let fixture = Fixture::new();
    let other = fixture.leased_root.join(AgentRunId::from_bytes(OTHER_RUN_ID_BYTES).to_hex());
    assert_changed(
        git_engine::create_agent_worktree(fixture.repo(), &other, run_id(), first_worktree_id())
            .expect_err("another run's lease path must be refused"),
    );
    assert!(!other.exists());
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    assert_changed(
        git_engine::remove_clean_agent_worktree(fixture.repo(), &other, &identity)
            .expect_err("another run's lease path must not remove worktree"),
    );
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}

#[test]
fn traversal_and_symlink_roots_are_refused() {
    let fixture = Fixture::new();
    let traversal = fixture.leased_root.join("..").join("repo");
    assert!(matches!(
        git_engine::create_agent_worktree(
            fixture.repo(),
            &traversal.join(run_id().to_hex()),
            run_id(),
            first_worktree_id()
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(AgentRunId::try_from("../escape".to_owned()).is_err());
    assert!(WorktreeId::try_from("/absolute".to_owned()).is_err());
    #[cfg(unix)]
    {
        let link = fixture.leased_root.with_file_name("leased-link");
        std::os::unix::fs::symlink(&fixture.leased_root, &link).expect("symlink must be created");
        assert!(matches!(
            git_engine::create_agent_worktree(
                fixture.repo(),
                &link.join(run_id().to_hex()),
                run_id(),
                first_worktree_id()
            ),
            Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
        ));
        let outside = fixture.leased_root.with_file_name("outside");
        std::fs::create_dir(&outside).expect("outside directory must exist");
        let target_link = fixture.leased_root.join(run_id().to_hex());
        std::os::unix::fs::symlink(&outside, &target_link)
            .expect("run target symlink must be created");
        assert!(matches!(
            git_engine::create_agent_worktree(
                fixture.repo(),
                &fixture.leased_root.join(run_id().to_hex()),
                run_id(),
                first_worktree_id()
            ),
            Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
        ));
        assert!(!outside.join(INITIAL_FILE).exists());
        assert!(!outside.join(GITLINK_FILE).exists());
    }
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
}

#[test]
fn removal_refuses_identity_outside_leased_root() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    let mut outside = identity.clone();
    outside.canonical_path = fixture.repo_path.clone();
    assert_changed(
        git_engine::remove_clean_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &outside,
        )
        .expect_err("repository checkout must not be removed"),
    );
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}

#[test]
fn active_checkout_removal_is_refused() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    let active_repo = identity.canonical_path.to_str().expect("worktree path must be UTF-8");
    assert!(matches!(
        git_engine::remove_clean_agent_worktree(
            active_repo,
            &fixture.leased_root.join(run_id().to_hex()),
            &identity
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
    assert!(fixture.repo_path.join(INITIAL_FILE).exists());
}

#[test]
fn linked_checkout_cannot_be_a_leased_root() {
    let fixture = Fixture::new();
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("first worktree must be created");
    assert!(matches!(
        git_engine::create_agent_worktree(
            fixture.repo(),
            &identity.canonical_path.join(AgentRunId::from_bytes(OTHER_RUN_ID_BYTES).to_hex()),
            AgentRunId::from_bytes(OTHER_RUN_ID_BYTES),
            WorktreeId::from_bytes(SECOND_WORKTREE_ID_BYTES),
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}

#[test]
fn invalid_paths_and_admin_identity_are_refused() {
    let fixture = Fixture::new();
    let oversized = format!("/{}", "x".repeat(OVERSIZED_PATH_BYTES));
    let traversal_repo = fixture.repo_path.join("..").join("repo");
    assert!(matches!(
        git_engine::create_agent_worktree(
            traversal_repo.to_str().unwrap(),
            &fixture.leased_root.join(run_id().to_hex()),
            run_id(),
            first_worktree_id(),
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(matches!(
        git_engine::create_agent_worktree(
            &oversized,
            &fixture.leased_root.join(run_id().to_hex()),
            run_id(),
            first_worktree_id(),
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(matches!(
        git_engine::create_agent_worktree(
            fixture.repo(),
            std::path::Path::new(&oversized).join(run_id().to_hex()).as_path(),
            run_id(),
            first_worktree_id(),
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    let identity = git_engine::create_agent_worktree(
        fixture.repo(),
        &fixture.leased_root.join(run_id().to_hex()),
        run_id(),
        first_worktree_id(),
    )
    .expect("worktree must be created");
    let mut malformed = identity.clone();
    malformed.admin_identity.push('x');
    assert!(matches!(
        git_engine::inspect_agent_worktree(
            fixture.repo(),
            &fixture.leased_root.join(run_id().to_hex()),
            &malformed
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidRequest })
    ));
    assert!(identity.canonical_path.join(INITIAL_FILE).exists());
}
