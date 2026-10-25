// see NGG-374: typed IPC commands and background jobs for stack operations.
use crate::common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git_engine::{STACK_ANCESTRY_MAX_COMMITS, StackRepository};
use ngg::error::IpcErrorCode;
use ngg::error::refusal::{IpcRefusal, IpcStackRefusal};
use rusqlite::{Connection, params};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ForeignStackTool, JobCancelRequest, JobCancellationPoint, JobCancellationReason, JobId,
    JobPhase, Stack, StackEdge, StackId, StackImportVerificationIssue,
    StackImportVerificationReason, StackMembershipChoice, StackMembershipKeep, StackMergeDetection,
    StackMergeKind, StackMergeProviderHint, StackNodeOutcome, StackNodePreviewVerdict,
    StackOperationState, StackPauseReason, StackProvenance, StackProviderBinding,
    StackRestorePointRefusal, StackRestorePointStatus, StackSyntheticAnchorVerdict,
};

mod stack_test_ops {
    use std::sync::Arc;

    use gitvane_core::stack_commands::STACK_SERVICES;
    use ngg::error::IpcError;
    use ngg::ipc::dispatch;
    use shared_types::Stack;

    pub async fn create_stack_impl(
        store: Arc<store::SqlStore>,
        repo_path: String,
        stack: Stack,
    ) -> Result<Stack, IpcError> {
        let target = repo_path.clone();
        dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
            gitvane_core::stack_commands::create_stack_impl(
                &STACK_SERVICES,
                store,
                target,
                stack,
                canonical,
                &context,
            )
        })
        .await
    }

    pub async fn update_stack_impl(
        store: Arc<store::SqlStore>,
        repo_path: String,
        stack: Stack,
    ) -> Result<Stack, IpcError> {
        let target = repo_path.clone();
        dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
            gitvane_core::stack_commands::update_stack_impl(
                &STACK_SERVICES,
                store,
                target,
                stack,
                canonical,
                &context,
            )
        })
        .await
    }

    pub async fn adopt_stack_candidate_impl(
        store: Arc<store::SqlStore>,
        repo_path: String,
        candidate_id: String,
        into_stack_id: Option<String>,
    ) -> Result<Stack, IpcError> {
        let target = repo_path.clone();
        dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
            gitvane_core::stack_commands::adopt_stack_candidate_impl(
                &STACK_SERVICES,
                store,
                target,
                candidate_id,
                into_stack_id,
                canonical,
                &context,
            )
        })
        .await
    }

    pub async fn delete_stack_impl(
        store: Arc<store::SqlStore>,
        repo_path: String,
        stack_id: String,
    ) -> Result<(), IpcError> {
        let target = repo_path.clone();
        dispatch::run_repository_stack_mutation(None, repo_path, None, move |canonical, context| {
            gitvane_core::stack_commands::delete_stack_impl(
                &STACK_SERVICES,
                store,
                target,
                stack_id,
                canonical,
                &context,
            )
        })
        .await
    }
}

const TEST_IDENTITY: &str = "ngg-374-test-identity";
const TRUNK_BRANCH: &str = "main";
const TRUNK_FILE: &str = "trunk.txt";
const STORE_RELEASE_BOUND: Duration = Duration::from_secs(10);
const STORE_RELEASE_POLL: Duration = Duration::from_millis(5);
// see NGG-428: a well-formed OID no object in the fixture repository carries.
const UNKNOWN_COMMIT_OID: &str = "1234567890abcdef1234567890abcdef12345678";
const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const MISSING_INITIAL_BRANCH: &str = "stack/missing-initial";
const ANCHOR_BRANCH_CONTENT: &str = "branch layer\n";
const ANCHOR_DESCENDANT_CONTENT: &str = "descendant edit\n";
const ANCHOR_TRUNK_CONTENT: &str = "trunk edit\n";
const ANCHOR_LANDING_FILE: &str = "landing.txt";
const ANCHOR_LANDING_CONTENT: &str = "landing marker\n";
const ANCHOR_UPSTREAM_MESSAGE: &str = "upstream layer";
const ANCHOR_DESCENDANT_MESSAGE: &str = "descendant layer";
const ANCHOR_LANDING_MESSAGE: &str = "land elsewhere";
const ANCHOR_TRUNK_MESSAGE: &str = "edit after landing";
const ANCHOR_STACK_ID: &str = "anchor-decline-ipc";
// see NGG-453: the secondary parent of the join at BRANCH_B.
const BRANCH_C: &str = "stack/c";
const UNRELATED_LOCAL_BRANCH: &str = "other";
const LOCAL_CHAIN_BRANCHES: [&str; 3] = [BRANCH_C, BRANCH_A, BRANCH_B];
const NON_RECORD_RESTORE_OPERATION_ID: &str = "restack-not-a-record-id";
const JOIN_STACK_ID: &str = "ngg-453-join-stack";
const JOIN_SECONDARY_EDGE_COUNT: usize = 1;
const JOIN_STACK_NODE_COUNT: usize = 3;
const CANCEL_AT_BOUNDARY: u32 = 2;
const GH_STACK_METADATA_FILE: &str = "gh-stack";
const IMPORT_HINT_REQUEST_NUMBER: u64 = 17;
const GIT_DIRECTORY: &str = ".git";
const GIT_HEAD_FILE: &str = "HEAD";
const IMPORT_SCHEMA_VERSION: u64 = 1;
const EXISTING_IMPORT_STACK_ID: &str = "ngg-411-existing-stack";
const MOVED_BRANCH_SUFFIX: &str = "-moved";
const IMPORT_TOOL_COUNT: usize = 3;
const GRAPHITE_DATABASE_FILE: &str = ".graphite_metadata.db";
const GRAPHITE_CONFIG_FILE: &str = ".graphite_repo_config";
const GRAPHITE_WAL_FILE: &str = ".graphite_metadata.db-wal";
const GRAPHITE_MIGRATIONS: [&str; 3] = [
    "20260211_initial_schema",
    "20260212_add_validation_columns",
    "20260220_add_parent_head_revision",
];
const GRAPHITE_FUTURE_MIGRATION: &str = "20260301_future";
const GRAPHITE_SCHEMA: &str = "
    CREATE TABLE kysely_migration (name VARCHAR(255) NOT NULL PRIMARY KEY, timestamp VARCHAR(255) NOT NULL);
    CREATE TABLE kysely_migration_lock (id VARCHAR(255) NOT NULL PRIMARY KEY, is_locked INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE branch_metadata (
        branch_name TEXT PRIMARY KEY NOT NULL,
        parent_branch_name TEXT,
        parent_branch_revision TEXT,
        last_submitted_version TEXT,
        state TEXT,
        children TEXT,
        branch_revision TEXT,
        validation_result TEXT,
        parent_head_revision TEXT
    );
";
const GRAPHITE_MIGRATION_TIMESTAMP: &str = "2026-02-20T00:00:00.000Z";
const GRAPHITE_TRUNK_RESULT: &str = "TRUNK";
const GRAPHITE_VALID_RESULT: &str = "VALID";
const GITBUTLER_STORAGE_DIRECTORY: &str = "gitbutler";
const GITBUTLER_DATABASE_FILE: &str = "but.sqlite";
const GITBUTLER_WAL_FILE: &str = "but.sqlite-wal";
const GITBUTLER_REQUIRED_MIGRATION: &str = "20260219130000";
const GITBUTLER_STACK_ID: &str = "matrix-stack";
const GITBUTLER_SCHEMA: &str =
    include_str!("../../crates/git-engine/tests/fixtures/stack_interop/git_butler/schema.sql");
const ORIGIN: &str = "origin";
const FIRST_BOUNDARY: u32 = 0;
const RUNNING_OPERATION_STATE: &str = "running";
const COMPLETED_OPERATION_STATE: &str = "completed";
const BLOCK_STACK_EDGE_WRITES: &str = "CREATE TRIGGER ngg_593_block_stack_edge BEFORE INSERT ON stack_edge BEGIN SELECT RAISE(ABORT, 'stack edge writes blocked'); END;";
const UNBLOCK_STACK_EDGE_WRITES: &str = "DROP TRIGGER ngg_593_block_stack_edge;";
const ONE_BOUNDARY: u32 = 1;

struct CancelAtBoundary {
    boundaries: AtomicU32,
    request: JobCancelRequest,
    phases: Mutex<Vec<JobPhase>>,
}

impl ngg::stack_commands::StackRestackCancellationSource for CancelAtBoundary {
    fn requested(
        &self,
        job_context: &dyn gitvane_core::stack_commands::StackJobContext,
    ) -> shared_errors::Result<bool> {
        let reached = self.boundaries.fetch_add(ONE_BOUNDARY, Ordering::SeqCst) + ONE_BOUNDARY;
        if reached == CANCEL_AT_BOUNDARY {
            let progress = ngg::ipc::dispatch::cancel_job(&self.request).unwrap();
            self.phases.lock().unwrap().push(progress.phase);
        }
        job_context.cancellation_requested()
    }
}

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn write_file(path: &Path, name: &str, content: &str) {
    std::fs::write(path.join(name), content).unwrap();
}

fn commit_all(path: &Path, message: &str) {
    git(path, &["add", "-A"]);
    git(path, &["commit", "-m", message]);
}

fn init_repo_with_trunk_file(path: &Path) {
    git(path, &["init", "-b", TRUNK_BRANCH]);
    git(path, &["config", "user.name", "Test"]);
    git(path, &["config", "user.email", "test@example.test"]);
    write_file(path, TRUNK_FILE, "line\n");
    commit_all(path, "trunk init");
}

fn discover_stack(path: &Path) -> Stack {
    let repo_path = path.to_str().unwrap();
    let identity_path = git_engine::repository_identity(repo_path).unwrap();
    let repository_identity = identity_path.to_str().unwrap();
    let repository = StackRepository::open(repo_path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let discovery = repository.discover_local_stacks(repository_identity, TRUNK_BRANCH).unwrap();
    assert!(discovery.rejected.is_empty());
    assert_eq!(discovery.stacks.len(), 1);
    let stack = discovery.stacks.into_iter().next().unwrap().stack().clone();
    assert!(!stack.nodes.is_empty());
    stack
}

fn build_linear_two_node_stack(path: &Path) -> Stack {
    init_repo_with_trunk_file(path);
    git(path, &["checkout", "-b", BRANCH_A]);
    write_file(path, "a.txt", "a\n");
    commit_all(path, "a commit");
    git(path, &["checkout", "-b", BRANCH_B]);
    write_file(path, "b.txt", "b\n");
    commit_all(path, "b commit");
    git(path, &["checkout", TRUNK_BRANCH]);
    discover_stack(path)
}

#[tokio::test]
async fn stacks_first_open_uses_persisted_backend_sequence() {
    const SESSION_ENV: &str = "NGG2009_STACK_SESSION";
    const REPOSITORY_ENV: &str = "NGG2009_STACK_REPOSITORY";
    const PRIOR_READS: usize = 3;
    if let Ok(session) = std::env::var(SESSION_ENV) {
        let data_dir = workspace_runtime::app_data::app_data_dir().unwrap();
        ngg::ipc::dispatch::initialize_scheduler(&data_dir).unwrap();
        let repository = PathBuf::from(std::env::var(REPOSITORY_ENV).unwrap());
        let store_dir = data_dir.join("store");
        std::fs::create_dir_all(&store_dir).unwrap();
        let store = sql_store_fixture(&store_dir).await;
        enroll(&repository);
        let reads = if session == "first" { PRIOR_READS } else { 1 };
        for _ in 0..reads {
            ngg::stack_commands::list_stacks_for_repository_impl(
                &store,
                repository.to_str().unwrap().to_owned(),
            )
            .await
            .unwrap();
        }
        let ledger = store::JobSequenceLedger::open(&data_dir).unwrap();
        std::fs::write(data_dir.join(session), ledger.max_sequence().unwrap().to_string()).unwrap();
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let repository = directory.path().join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    init_repo_with_trunk_file(&repository);
    let executable = std::env::current_exe().unwrap();
    let mut issued = Vec::new();
    for session in ["first", "second"] {
        let result = Command::new(&executable)
            .args(["--exact", "stack_commands::stacks_first_open_uses_persisted_backend_sequence"])
            .env(workspace_runtime::app_data::DATA_DIR_ENV_VAR, directory.path())
            .env(SESSION_ENV, session)
            .env(REPOSITORY_ENV, &repository)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        issued.push(
            std::fs::read_to_string(directory.path().join(session))
                .unwrap()
                .parse::<u32>()
                .unwrap(),
        );
    }
    assert!(issued[0] > PRIOR_READS as u32);
    assert!(issued[1] > issued[0]);
}

#[tokio::test]
async fn typed_ipc_list_returns_local_chain_as_candidate_without_persisting() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo_with_trunk_file(path);
    for branch in LOCAL_CHAIN_BRANCHES {
        git(path, &["checkout", "-b", branch]);
        write_file(path, &format!("{}.txt", branch.replace('/', "-")), branch);
        commit_all(path, branch);
    }
    git(path, &["checkout", TRUNK_BRANCH]);
    git(path, &["checkout", "-b", UNRELATED_LOCAL_BRANCH]);
    write_file(path, "other.txt", UNRELATED_LOCAL_BRANCH);
    commit_all(path, UNRELATED_LOCAL_BRANCH);
    git(path, &["checkout", LOCAL_CHAIN_BRANCHES[2]]);
    enroll(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let repo_path = path.to_str().unwrap().to_string();

    let listing = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert!(listing.stacks.is_empty());
    assert_eq!(listing.candidates.len(), 1);
    let stack = &listing.candidates[0].stack;
    assert_eq!(stack.nodes.len(), LOCAL_CHAIN_BRANCHES.len());
    let names: Vec<&str> = stack.nodes.iter().map(|node| node.branch_name.as_str()).collect();
    assert_eq!(names, LOCAL_CHAIN_BRANCHES);
    assert_eq!(stack.trunk_branch, TRUNK_BRANCH);
    assert!(!stack.nodes.iter().any(|node| node.branch_name == UNRELATED_LOCAL_BRANCH));
    let missing =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap_err();
    assert!(matches!(missing.code, IpcErrorCode::NotFound));
}

#[tokio::test]
async fn adopting_then_deleting_a_candidate_returns_it_to_discovery() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    build_linear_two_node_stack(path);
    enroll(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let repo_path = path.to_str().unwrap().to_string();
    let listing = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert!(listing.stacks.is_empty());
    assert_eq!(listing.candidates.len(), 1);
    let candidate_id = listing.candidates[0].stack.id.as_str().to_string();
    let adopted = stack_test_ops::adopt_stack_candidate_impl(
        store.clone(),
        repo_path.clone(),
        candidate_id.clone(),
        None,
    )
    .await
    .unwrap();
    let listing = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert_eq!(listing.stacks.len(), 1);
    assert!(listing.candidates.is_empty());
    assert_eq!(listing.stacks[0], adopted);
    stack_test_ops::delete_stack_impl(store.clone(), repo_path.clone(), candidate_id)
        .await
        .unwrap();
    let listing = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert!(listing.stacks.is_empty());
    assert_eq!(listing.candidates.len(), 1);
    let listed_id = listing.candidates[0].stack.id.as_str().to_string();

    git(path, &["checkout", BRANCH_B]);
    write_file(path, "rebased.txt", "new tip\n");
    commit_all(path, "branch moved after listing");
    git(path, &["checkout", TRUNK_BRANCH]);

    let error = stack_test_ops::adopt_stack_candidate_impl(
        store.clone(),
        repo_path.clone(),
        listed_id,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Validation);
    let listing =
        ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path).await.unwrap();
    assert!(listing.stacks.is_empty());
    assert_eq!(listing.candidates.len(), 1);
}

#[tokio::test]
async fn adopting_overlap_replaces_edges_for_saved_nodes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    build_linear_two_node_stack(path);
    git(path, &["checkout", BRANCH_B]);
    git(path, &["checkout", "-b", BRANCH_C]);
    write_file(path, "c.txt", "c\n");
    commit_all(path, "c commit");
    git(path, &["checkout", TRUNK_BRANCH]);
    git(path, &["branch", "-D", BRANCH_B]);
    let mut saved = discover_stack(path);
    saved.id = StackId::new("saved-overlap".to_string());
    assert_eq!(saved.nodes.len(), 2);
    let binding = StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account-1".to_string(),
        remote_repository_id: "remote-1".to_string(),
        source_repository_id: None,
        change_request_number: IMPORT_HINT_REQUEST_NUMBER,
        last_seen_head_oid: saved.nodes[0].tip_oid.clone(),
        target_branch: TRUNK_BRANCH.to_string(),
        state: ProviderRequestState::Open,
    };
    let bound_branch = saved.nodes[0].branch_name.clone();
    saved.nodes[0].provider_binding = Some(binding.clone());
    assert!(
        saved
            .edges
            .iter()
            .any(|edge| { edge.child_branch == BRANCH_C && edge.parent_branch == BRANCH_A })
    );
    enroll(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let repo_path = path.to_str().unwrap().to_string();
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), saved.clone())
        .await
        .unwrap();
    git(path, &["branch", BRANCH_B, &format!("{BRANCH_C}~1")]);

    let listing = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert_eq!(listing.stacks.len(), 1);
    assert_eq!(listing.stacks[0], saved);
    assert_eq!(listing.candidates.len(), 1);
    assert_eq!(listing.candidates[0].overlapping_stack_ids, vec![saved.id.clone()]);
    let adopted = stack_test_ops::adopt_stack_candidate_impl(
        store.clone(),
        repo_path.clone(),
        listing.candidates[0].stack.id.as_str().to_string(),
        Some(saved.id.as_str().to_string()),
    )
    .await
    .unwrap();
    assert_eq!(adopted.nodes.len(), 3);
    assert_eq!(
        adopted
            .nodes
            .iter()
            .find(|node| node.branch_name == bound_branch)
            .unwrap()
            .provider_binding,
        Some(binding)
    );
    assert_eq!(adopted.edges.len(), adopted.nodes.len());
    assert!(
        adopted
            .edges
            .iter()
            .any(|edge| { edge.child_branch == BRANCH_C && edge.parent_branch == BRANCH_B })
    );
    assert!(
        !adopted
            .edges
            .iter()
            .any(|edge| { edge.child_branch == BRANCH_C && edge.parent_branch == BRANCH_A })
    );
    let shown =
        ngg::stack_commands::get_stack_impl(&store, repo_path, saved.id.as_str().to_string())
            .await
            .unwrap();
    assert_eq!(shown, adopted);
}

#[tokio::test]
async fn rejected_large_discovery_keeps_saved_stack_visible() {
    const BULK_PREFIX: &str = "huge/";
    const VALID_BOTTOM: &str = "valid/bottom";
    const VALID_TOP: &str = "valid/top";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut saved = build_linear_two_node_stack(path);
    saved.id = StackId::new("saved-before-rejection".to_string());
    enroll(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let repo_path = path.to_str().unwrap().to_string();
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), saved.clone())
        .await
        .unwrap();
    let repository = git2::Repository::open(path).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let trunk = repository.refname_to_id("refs/heads/main").unwrap();
    let trunk_commit = repository.find_commit(trunk).unwrap();
    let trunk_tree = trunk_commit.tree().unwrap();
    let valid_bottom = repository
        .commit(
            Some(&format!("refs/heads/{VALID_BOTTOM}")),
            &signature,
            &signature,
            VALID_BOTTOM,
            &trunk_tree,
            &[&trunk_commit],
        )
        .unwrap();
    let valid_parent = repository.find_commit(valid_bottom).unwrap();
    repository
        .commit(
            Some(&format!("refs/heads/{VALID_TOP}")),
            &signature,
            &signature,
            VALID_TOP,
            &trunk_tree,
            &[&valid_parent],
        )
        .unwrap();
    let mut parent = trunk;
    for index in 0..=git_engine::STACK_MAX_NODES {
        let ancestor = repository.find_commit(parent).unwrap();
        let tree = ancestor.tree().unwrap();
        let name = format!("{BULK_PREFIX}{index:03}");
        parent = repository
            .commit(
                Some(&format!("refs/heads/{name}")),
                &signature,
                &signature,
                &name,
                &tree,
                &[&ancestor],
            )
            .unwrap();
    }

    let listing =
        ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path).await.unwrap();
    assert_eq!(listing.stacks.len(), 1);
    assert_eq!(listing.stacks[0].id, saved.id);
    assert_eq!(listing.candidates.len(), 1);
    assert!(listing.candidates[0].stack.nodes.iter().any(|node| node.branch_name == VALID_TOP));
    assert_eq!(listing.rejected.len(), 1);
    assert_eq!(listing.rejected[0].branch_names.len(), git_engine::STACK_MAX_NODES + 1);
    assert!(listing.rejected[0].reason.contains("more than"));
}

#[tokio::test]
async fn ipc_list_keeps_saved_stack_when_repository_is_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut saved = build_linear_two_node_stack(path);
    saved.id = StackId::new("saved-unavailable-repository".to_string());
    enroll(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let repo_path = path.to_str().unwrap().to_string();
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), saved.clone())
        .await
        .unwrap();
    std::fs::remove_dir_all(path).unwrap();

    let listing =
        ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path).await.unwrap();

    assert_eq!(listing.stacks.len(), 1);
    assert_eq!(listing.stacks[0].id, saved.id);
    assert_eq!(listing.discovery_state, shared_types::StackDiscoveryState::RepositoryUnavailable);
}

#[tokio::test]
async fn ipc_list_marks_removed_linked_worktree_discovery_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let repository_path = directory.path().join("repository");
    std::fs::create_dir(&repository_path).unwrap();
    let saved = build_linear_two_node_stack(&repository_path);
    enroll(&repository_path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let root_path = repository_path.to_str().unwrap().to_string();
    stack_test_ops::create_stack_impl(store.clone(), root_path, saved.clone()).await.unwrap();

    let worktree_path = directory.path().join("linked");
    let worktree_arg = worktree_path.to_str().unwrap();
    git(&repository_path, &["worktree", "add", "-b", "linked", worktree_arg]);
    enroll(&worktree_path);
    let linked_path = worktree_arg.to_string();
    let before = ngg::stack_commands::list_stacks_for_repository_impl(&store, linked_path.clone())
        .await
        .unwrap();
    assert_eq!(before.stacks.len(), 1);
    assert_eq!(before.discovery_state, shared_types::StackDiscoveryState::Available);

    git(&repository_path, &["worktree", "remove", worktree_arg]);
    let after =
        ngg::stack_commands::list_stacks_for_repository_impl(&store, linked_path).await.unwrap();

    assert_eq!(after.stacks.len(), 1);
    assert_eq!(after.stacks[0].id, saved.id);
    assert_eq!(after.discovery_state, shared_types::StackDiscoveryState::RepositoryUnavailable);
}

fn build_conflicting_two_node_stack(path: &Path) -> Stack {
    init_repo_with_trunk_file(path);
    git(path, &["checkout", "-b", BRANCH_A]);
    write_file(path, "a.txt", "a\n");
    commit_all(path, "a commit");
    git(path, &["checkout", "-b", BRANCH_B]);
    write_file(path, TRUNK_FILE, "branch edit\n");
    commit_all(path, "b edits the trunk file");
    git(path, &["checkout", TRUNK_BRANCH]);
    discover_stack(path)
}

enum AnchorLanding {
    RebaseMerged,
    Untouched,
}

fn build_anchor_landing_stack(path: &Path, landing: AnchorLanding) -> (Stack, String, String) {
    init_repo_with_trunk_file(path);
    let split = git(path, &["rev-parse", TRUNK_BRANCH]);
    git(path, &["checkout", "-b", BRANCH_A]);
    write_file(path, TRUNK_FILE, ANCHOR_BRANCH_CONTENT);
    commit_all(path, ANCHOR_UPSTREAM_MESSAGE);
    let fork = git(path, &["rev-parse", BRANCH_A]);
    git(path, &["checkout", "-b", BRANCH_B]);
    write_file(path, TRUNK_FILE, ANCHOR_DESCENDANT_CONTENT);
    commit_all(path, ANCHOR_DESCENDANT_MESSAGE);
    let descendant = git(path, &["rev-parse", BRANCH_B]);
    git(path, &["checkout", TRUNK_BRANCH]);
    write_file(path, ANCHOR_LANDING_FILE, ANCHOR_LANDING_CONTENT);
    commit_all(path, ANCHOR_LANDING_MESSAGE);
    match landing {
        AnchorLanding::RebaseMerged => {
            git(path, &["cherry-pick", BRANCH_A]);
        }
        AnchorLanding::Untouched => {}
    }
    write_file(path, TRUNK_FILE, ANCHOR_TRUNK_CONTENT);
    commit_all(path, ANCHOR_TRUNK_MESSAGE);

    let identity = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    let stack = Stack {
        id: StackId::new(ANCHOR_STACK_ID.to_string()),
        repository_identity: identity.to_str().unwrap().to_string(),
        trunk_branch: TRUNK_BRANCH.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![stack_node(BRANCH_B, &descendant)],
        edges: vec![stack_edge(BRANCH_B, TRUNK_BRANCH, &fork, true)],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    (stack, fork, split)
}

fn advance_trunk(path: &Path, content: &str, message: &str) {
    git(path, &["checkout", TRUNK_BRANCH]);
    write_file(path, TRUNK_FILE, content);
    commit_all(path, message);
}

fn move_branch_forward(path: &Path, branch: &str) {
    git(path, &["checkout", branch]);
    write_file(path, "later.txt", "later\n");
    commit_all(path, "branch moves further");
    git(path, &["checkout", TRUNK_BRANCH]);
}

fn stack_node(branch_name: &str, tip_oid: &str) -> shared_types::StackNode {
    shared_types::StackNode {
        branch_name: branch_name.to_string(),
        tip_oid: tip_oid.to_string(),
        provider_binding: None,
    }
}

fn stack_edge(child: &str, parent: &str, fork_oid: &str, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: fork_oid.to_string(),
        primary,
    }
}

// see NGG-453: BRANCH_B merges BRANCH_C into the BRANCH_A chain, so the join
// gate is derived from whether trunk already carries BRANCH_C.
fn build_join_stack(path: &Path) -> Stack {
    init_repo_with_trunk_file(path);
    let trunk_tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "-b", BRANCH_A]);
    write_file(path, "a.txt", "a\n");
    commit_all(path, "a commit");
    let branch_a_tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "-b", BRANCH_C, TRUNK_BRANCH]);
    write_file(path, "c.txt", "c\n");
    commit_all(path, "c commit");
    let branch_c_tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "-b", BRANCH_B, BRANCH_A]);
    git(path, &["merge", "--no-ff", "-m", "b joins c", BRANCH_C]);
    let branch_b_tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", TRUNK_BRANCH]);
    let identity_path = git_engine::repository_identity(path.to_str().unwrap()).unwrap();
    Stack {
        id: StackId::new(JOIN_STACK_ID.to_string()),
        repository_identity: identity_path.to_str().unwrap().to_string(),
        trunk_branch: TRUNK_BRANCH.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            stack_node(BRANCH_A, &branch_a_tip),
            stack_node(BRANCH_C, &branch_c_tip),
            stack_node(BRANCH_B, &branch_b_tip),
        ],
        edges: vec![
            stack_edge(BRANCH_A, TRUNK_BRANCH, &trunk_tip, true),
            stack_edge(BRANCH_C, TRUNK_BRANCH, &trunk_tip, true),
            stack_edge(BRANCH_B, BRANCH_A, &branch_a_tip, true),
            stack_edge(BRANCH_B, BRANCH_C, &branch_c_tip, false),
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn enroll(path: &Path) {
    common::initialize_desktop_workers();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(path).unwrap();
    ngg::ipc::dispatch::grant_repository_to_scope(
        identity,
        path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();
}

fn git_directory(path: &Path) -> PathBuf {
    path.join(GIT_DIRECTORY)
}

fn metadata_bytes(paths: &[PathBuf]) -> Vec<Vec<u8>> {
    paths.iter().map(|entry| std::fs::read(entry).unwrap()).collect()
}

fn assert_metadata_bytes_unchanged(paths: &[PathBuf], before: &[Vec<u8>]) {
    assert_eq!(paths.len(), before.len());
    for (path, expected) in paths.iter().zip(before) {
        assert_eq!(std::fs::read(path).unwrap(), *expected, "{}", path.display());
    }
}

fn write_gh_stack_metadata(path: &Path) -> Vec<PathBuf> {
    let document = serde_json::json!({
        "schemaVersion": IMPORT_SCHEMA_VERSION,
        "stacks": [{
            "trunk": { "branch": TRUNK_BRANCH },
            "branches": [{ "branch": BRANCH_A }, { "branch": BRANCH_B }],
        }],
    });
    let metadata = git_directory(path).join(GH_STACK_METADATA_FILE);
    std::fs::write(&metadata, serde_json::to_vec(&document).unwrap()).unwrap();
    vec![metadata]
}

fn write_graphite_metadata(path: &Path, future_migration: bool) -> Vec<PathBuf> {
    let metadata = git_directory(path).join(GRAPHITE_DATABASE_FILE);
    let main = git(path, &["rev-parse", TRUNK_BRANCH]);
    let a = git(path, &["rev-parse", BRANCH_A]);
    let b = git(path, &["rev-parse", BRANCH_B]);
    let connection = Connection::open(&metadata).unwrap();
    connection.execute_batch(GRAPHITE_SCHEMA).unwrap();
    for migration in GRAPHITE_MIGRATIONS {
        connection
            .execute(
                "INSERT INTO kysely_migration (name, timestamp) VALUES (?1, ?2)",
                params![migration, GRAPHITE_MIGRATION_TIMESTAMP],
            )
            .unwrap();
    }
    if future_migration {
        connection
            .execute(
                "INSERT INTO kysely_migration (name, timestamp) VALUES (?1, ?2)",
                params![GRAPHITE_FUTURE_MIGRATION, GRAPHITE_MIGRATION_TIMESTAMP],
            )
            .unwrap();
    }
    connection
        .execute(
            "INSERT INTO kysely_migration_lock (id, is_locked) VALUES (?1, ?2)",
            params!["matrix", 0_i64],
        )
        .unwrap();
    for (branch, parent, parent_revision, children, revision, validation) in [
        (TRUNK_BRANCH, None, None, r#"["stack/a"]"#, None, GRAPHITE_TRUNK_RESULT),
        (
            BRANCH_A,
            Some(TRUNK_BRANCH),
            Some(main.as_str()),
            r#"["stack/b"]"#,
            Some(a.as_str()),
            GRAPHITE_VALID_RESULT,
        ),
        (BRANCH_B, Some(BRANCH_A), Some(a.as_str()), "[]", Some(b.as_str()), GRAPHITE_VALID_RESULT),
    ] {
        connection
            .execute(
                "INSERT INTO branch_metadata (branch_name, parent_branch_name, parent_branch_revision, children, branch_revision, validation_result) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![branch, parent, parent_revision, children, revision, validation],
            )
            .unwrap();
    }
    connection.close().unwrap();
    let config = git_directory(path).join(GRAPHITE_CONFIG_FILE);
    std::fs::write(&config, br#"{"trunk":"main","lastFetchedFeatureFlagsInMs":1}"#).unwrap();
    vec![metadata, config]
}

fn write_gitbutler_metadata(path: &Path, unsupported_version: bool) -> Vec<PathBuf> {
    let storage = git_directory(path).join(GITBUTLER_STORAGE_DIRECTORY);
    std::fs::create_dir_all(&storage).unwrap();
    let metadata = storage.join(GITBUTLER_DATABASE_FILE);
    let main = git(path, &["rev-parse", TRUNK_BRANCH]);
    git(path, &["update-ref", "refs/remotes/origin/main", &main]);
    let a = git(path, &["rev-parse", BRANCH_A]);
    let b = git(path, &["rev-parse", BRANCH_B]);
    let connection = Connection::open(&metadata).unwrap();
    connection.execute_batch(GITBUTLER_SCHEMA).unwrap();
    connection
        .pragma_update(None, "user_version", if unsupported_version { 1_i64 } else { 0_i64 })
        .unwrap();
    connection
        .execute(
            "INSERT INTO __diesel_schema_migrations (version) VALUES (?1)",
            params![GITBUTLER_REQUIRED_MIGRATION],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO vb_state (id, default_target_remote_name, default_target_branch_name, default_target_sha) VALUES (1, ?1, ?2, ?3)",
            params![ORIGIN, TRUNK_BRANCH, main],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO vb_stacks (id, sort_order, in_workspace) VALUES (?1, ?2, ?3)",
            params![GITBUTLER_STACK_ID, 0_i64, 1_i64],
        )
        .unwrap();
    for (position, branch, oid) in [(0_i64, BRANCH_A, a), (1_i64, BRANCH_B, b)] {
        connection
            .execute(
                "INSERT INTO vb_stack_heads (stack_id, position, name, head_sha, archived) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![GITBUTLER_STACK_ID, position, branch, oid, 0_i64],
            )
            .unwrap();
    }
    connection.close().unwrap();
    vec![metadata]
}

fn write_import_metadata(
    path: &Path,
    tool: ForeignStackTool,
    unsupported_version: bool,
) -> Vec<PathBuf> {
    match tool {
        ForeignStackTool::GhStack => write_gh_stack_metadata(path),
        ForeignStackTool::Graphite => write_graphite_metadata(path, unsupported_version),
        ForeignStackTool::GitButler => write_gitbutler_metadata(path, unsupported_version),
    }
}

fn busy_sidecar(path: &Path, tool: ForeignStackTool) -> PathBuf {
    match tool {
        ForeignStackTool::GhStack => panic!("gh-stack has no SQLite busy sidecar fixture"),
        ForeignStackTool::Graphite => git_directory(path).join(GRAPHITE_WAL_FILE),
        ForeignStackTool::GitButler => {
            git_directory(path).join(GITBUTLER_STORAGE_DIRECTORY).join(GITBUTLER_WAL_FILE)
        }
    }
}

fn tool_label(tool: ForeignStackTool) -> &'static str {
    match tool {
        ForeignStackTool::GhStack => "gh-stack",
        ForeignStackTool::Graphite => "Graphite",
        ForeignStackTool::GitButler => "GitButler",
    }
}

fn branch_names(stack: &Stack) -> Vec<String> {
    stack.nodes.iter().map(|node| node.branch_name.clone()).collect()
}

fn job(sequence: u32) -> JobId {
    JobId { query_key: format!("ngg-374-stack-commands-{sequence}"), sequence }
}

async fn sql_store_fixture(directory: &Path) -> Arc<store::SqlStore> {
    let deadline = std::time::Instant::now() + STORE_RELEASE_BOUND;
    loop {
        match store::open_app_sql_store(directory) {
            Err(shared_errors::Error::AgentBus {
                reason: shared_errors::AgentBusRejection::GuiOwnerBusy,
            }) if std::time::Instant::now() < deadline => {
                tokio::time::sleep(STORE_RELEASE_POLL).await;
            }
            opened => return Arc::new(opened.unwrap()),
        }
    }
}

async fn release_store(store: Arc<store::SqlStore>) {
    let deadline = std::time::Instant::now() + STORE_RELEASE_BOUND;
    while Arc::strong_count(&store) > 1 {
        assert!(std::time::Instant::now() < deadline, "job retained the store past its bound");
        tokio::time::sleep(STORE_RELEASE_POLL).await;
    }
    drop(store);
}

fn node_tip(stack: &Stack, branch: &str) -> String {
    stack.nodes.iter().find(|node| node.branch_name == branch).unwrap().tip_oid.clone()
}

fn edge_fork(stack: &Stack, child: &str, parent: &str) -> String {
    stack
        .edges
        .iter()
        .find(|edge| edge.child_branch == child && edge.parent_branch == parent)
        .unwrap()
        .fork_oid
        .clone()
}

async fn stored_stack(store: &store::SqlStore, repo_path: &str, stack: &Stack) -> Stack {
    ngg::stack_commands::get_stack_impl(store, repo_path.to_string(), stack.id.as_str().to_string())
        .await
        .unwrap()
}

fn operation_state(connection: &Connection, operation_id: &str) -> String {
    connection
        .query_row(
            "SELECT state FROM stack_operation WHERE id = ?1",
            params![operation_id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn unscoped_repository_paths_are_rejected_before_any_git_or_store_access() {
    common::initialize_desktop_workers();
    let placeholder = Stack {
        id: shared_types::StackId::new("placeholder".to_string()),
        repository_identity: TEST_IDENTITY.to_string(),
        trunk_branch: TRUNK_BRANCH.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: shared_types::StackProvenance::Native {},
        nodes: Vec::new(),
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };

    let invalid_uri =
        ngg::stack_commands::preview_stack_restack_impl(String::new(), placeholder.clone())
            .await
            .unwrap_err();
    assert!(matches!(invalid_uri.code, IpcErrorCode::RepositoryUriInvalid));

    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init", "-b", TRUNK_BRANCH]);
    let not_granted = ngg::stack_commands::preview_stack_restack_impl(
        directory.path().to_str().unwrap().to_string(),
        placeholder,
    )
    .await
    .unwrap_err();
    assert!(matches!(not_granted.code, IpcErrorCode::RepositoryNotInSession));
}

#[tokio::test]
async fn apply_stack_restack_rejects_a_stale_preview_without_writing_a_journal_entry() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    move_branch_forward(path, BRANCH_B);

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let repository_identity = git_engine::repository_identity(path.to_str().unwrap())
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let decoy_id = store::RecordId::generate().unwrap();
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: decoy_id.clone(),
            stack_id: "decoy-stack".to_string(),
            repository_identity,
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Running,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();

    let error = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack,
        preview,
        job(1),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ExpectedTipMismatch })
    );

    let incomplete = ngg::stack_commands::list_incomplete_stack_operations_impl(&store, repo_path)
        .await
        .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id.as_str(), decoy_id.as_str());
}

#[tokio::test]
async fn a_conflicted_apply_pauses_into_a_resumable_journal_that_survives_a_store_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack,
        preview,
        job(2),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));

    let incomplete =
        ngg::stack_commands::list_incomplete_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id, operation.id);

    release_store(store).await;
    let restarted = sql_store_fixture(store_directory.path()).await;
    let recovered =
        ngg::stack_commands::list_incomplete_stack_operations_impl(&restarted, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, operation.id);
    assert!(matches!(recovered[0].state, StackOperationState::Paused { .. }));

    let fetched = ngg::stack_commands::get_stack_operation_impl(
        &restarted,
        repo_path,
        operation.id.as_str().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.id, operation.id);
}

#[tokio::test]
async fn a_rebase_merged_upstream_has_an_ipc_anchor_verdict_but_an_untouched_one_does_not() {
    let rebased_directory = tempfile::tempdir().unwrap();
    let rebased_path = rebased_directory.path();
    let (rebased_stack, rebased_fork, rebased_split) =
        build_anchor_landing_stack(rebased_path, AnchorLanding::RebaseMerged);
    enroll(rebased_path);
    let rebased_repo_path = rebased_path.to_str().unwrap().to_string();
    let rebased_detection = ngg::stack_commands::detect_stack_merge_impl(
        rebased_repo_path.clone(),
        rebased_fork.clone(),
        rebased_split.clone(),
        git(rebased_path, &["rev-parse", TRUNK_BRANCH]),
        StackMergeProviderHint::Unknown,
    )
    .await
    .unwrap();
    match rebased_detection {
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Rebase, matched } => {
            assert!(!matched.is_empty());
            assert_eq!(matched[0].branch_commit_oid, rebased_fork);
        }
        other => panic!("expected a rebase-merged upstream: {other:?}"),
    }
    let rebased_preview = ngg::stack_commands::preview_stack_restack_impl(
        rebased_repo_path.clone(),
        rebased_stack.clone(),
    )
    .await
    .unwrap();
    assert!(!rebased_stack.nodes.is_empty());
    assert_eq!(rebased_preview.nodes.len(), rebased_stack.nodes.len());
    assert_eq!(rebased_preview.nodes[0].verdict, StackNodePreviewVerdict::NeedsResolution);
    let collapse = rebased_preview.nodes[0]
        .merge_base_collapse
        .as_ref()
        .expect("the rebase decline must reach the IPC preview");
    assert_eq!(collapse.anchor_verdict, StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged);
    assert_eq!(collapse.fork_oid, rebased_fork);
    assert_eq!(collapse.graph_merge_base_oid, rebased_split);
    assert_eq!(collapse.recovered_anchor_oid, None);
    let rebased_verdict = collapse.anchor_verdict;

    let untouched_directory = tempfile::tempdir().unwrap();
    let untouched_path = untouched_directory.path();
    let (untouched_stack, untouched_fork, untouched_split) =
        build_anchor_landing_stack(untouched_path, AnchorLanding::Untouched);
    enroll(untouched_path);
    let untouched_repo_path = untouched_path.to_str().unwrap().to_string();
    let untouched_detection = ngg::stack_commands::detect_stack_merge_impl(
        untouched_repo_path.clone(),
        untouched_fork,
        untouched_split,
        git(untouched_path, &["rev-parse", TRUNK_BRANCH]),
        StackMergeProviderHint::Unknown,
    )
    .await
    .unwrap();
    assert_eq!(untouched_detection, StackMergeDetection::NotMerged);
    let untouched_preview = ngg::stack_commands::preview_stack_restack_impl(
        untouched_repo_path,
        untouched_stack.clone(),
    )
    .await
    .unwrap();
    assert!(!untouched_stack.nodes.is_empty());
    assert_eq!(untouched_preview.nodes.len(), untouched_stack.nodes.len());
    assert_eq!(untouched_preview.nodes[0].verdict, rebased_preview.nodes[0].verdict);
    assert_eq!(untouched_preview.nodes[0].merge_base_collapse, None);

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        rebased_repo_path.clone(),
        rebased_stack,
        rebased_preview,
        job(20),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));
    assert!(!operation.merge_base_collapses.is_empty());
    assert_eq!(operation.merge_base_collapses[0].collapse.anchor_verdict, rebased_verdict);
    release_store(store).await;
    let restarted = sql_store_fixture(store_directory.path()).await;
    let fetched = ngg::stack_commands::get_stack_operation_impl(
        &restarted,
        rebased_repo_path,
        operation.id.as_str().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.merge_base_collapses, operation.merge_base_collapses);
}

#[tokio::test]
async fn cancelling_a_queued_apply_returns_cancelled_without_an_incomplete_operation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let repository_identity = git_engine::repository_identity(path.to_str().unwrap())
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let decoy_id = store::RecordId::generate().unwrap();
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: decoy_id.clone(),
            stack_id: "decoy-stack".to_string(),
            repository_identity,
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Running,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();

    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(ngg::ipc::dispatch::run_repository_stack_mutation(
        None,
        repo_path.clone(),
        None,
        move |_, _| -> shared_errors::Result<()> {
            started.send(()).unwrap();
            wait.recv().unwrap();
            Ok(())
        },
    ));
    ready.await.unwrap();
    let job_id = job(3);
    let apply = tokio::spawn(ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack,
        preview,
        job_id.clone(),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    ));
    let cancel_request =
        JobCancelRequest { job: job_id, reason: JobCancellationReason::RequestedByUser };

    let cancellation = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match ngg::ipc::dispatch::cancel_job(&cancel_request) {
                Ok(progress) => break progress,
                Err(error) if error.code == IpcErrorCode::JobNotFound => {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                Err(error) => panic!("queued cancellation failed: {error:?}"),
            }
        }
    })
    .await;
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    cancellation.unwrap();
    let outcome = apply.await.unwrap();

    let error = outcome.unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::JobCancelled));

    let incomplete = ngg::stack_commands::list_incomplete_stack_operations_impl(&store, repo_path)
        .await
        .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id.as_str(), decoy_id.as_str());
}

#[tokio::test]
async fn cancel_job_on_a_running_restack_apply_leaves_a_resumable_journal_that_continue_finishes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves ahead of the stack");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();
    assert_eq!(preview.nodes.len(), 2);

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let original_a = git(path, &["rev-parse", BRANCH_A]);
    let original_b = git(path, &["rev-parse", BRANCH_B]);

    let apply_job = job(16);
    let source: &'static CancelAtBoundary = Box::leak(Box::new(CancelAtBoundary {
        boundaries: AtomicU32::new(FIRST_BOUNDARY),
        request: JobCancelRequest {
            job: apply_job.clone(),
            reason: JobCancellationReason::RequestedByUser,
        },
        phases: Mutex::new(Vec::new()),
    }));

    let error = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack,
        preview,
        apply_job.clone(),
        source,
    )
    .await
    .unwrap_err();
    assert_eq!(source.boundaries.load(Ordering::SeqCst), CANCEL_AT_BOUNDARY);
    let flagged = source.phases.lock().unwrap().clone();
    assert_eq!(flagged.len(), 1);
    assert!(
        matches!(flagged[0], JobPhase::Running),
        "cancel_job must have flagged a running restack, found {:?}",
        flagged[0]
    );
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackCancelled })
    );
    let phase = ngg::ipc::dispatch::poll_job(&apply_job).unwrap().phase;
    assert!(
        matches!(
            phase,
            JobPhase::Cancelled {
                reason: JobCancellationReason::RequestedByUser,
                point: JobCancellationPoint::SafePoint,
            }
        ),
        "a restack that stopped at a node boundary must report a safe point, found {phase:?}"
    );

    let replayed_a = git(path, &["rev-parse", BRANCH_A]);
    assert_ne!(replayed_a, original_a);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), original_b);

    let recoverable =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    let recoverable_before = recoverable.len();
    assert_eq!(recoverable_before, 1);
    let pauses = match &recoverable[0].state {
        StackOperationState::Paused { pauses } => pauses.clone(),
        other => panic!("cancellation must leave a paused operation, found {other:?}"),
    };
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].reason, StackPauseReason::Cancelled);
    assert!(pauses[0].conflicted_paths.is_empty());
    assert_eq!(pauses[0].blocked_descendants, Vec::<String>::new());
    assert!(
        !Path::new(&pauses[0].worktree_path).exists(),
        "a node-boundary stop must not materialize a pause worktree"
    );

    let resumed = ngg::stack_commands::continue_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        recoverable[0].id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(17),
    )
    .await
    .unwrap();
    assert!(matches!(resumed.state, StackOperationState::Completed));
    assert_eq!(git(path, &["rev-parse", BRANCH_A]), replayed_a);
    let parent_of_b = format!("{BRANCH_B}^");
    assert_eq!(git(path, &["rev-parse", &parent_of_b]), replayed_a);
    assert_ne!(git(path, &["rev-parse", BRANCH_B]), original_b);

    let still_recoverable =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path)
            .await
            .unwrap();
    assert!(
        still_recoverable.is_empty(),
        "{recoverable_before} operation(s) were recoverable before the resume, none may remain"
    );
}

#[tokio::test]
async fn failed_stack_operations_are_recoverable_but_not_incomplete() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(4),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));

    let record_id = store::RecordId::parse(operation.id.as_str()).unwrap();
    let repository_identity = git_engine::repository_identity(path.to_str().unwrap())
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let decoy_id = store::RecordId::generate().unwrap();
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: decoy_id.clone(),
            stack_id: "decoy-stack".to_string(),
            repository_identity: repository_identity.clone(),
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Running,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();
    let updated_at =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    store
        .transition_stack_operation_state(
            record_id,
            repository_identity,
            store::StackOperationStateRecord::Failed { detail: "synthetic failure".to_string() },
            updated_at,
        )
        .await
        .unwrap();

    let incomplete =
        ngg::stack_commands::list_incomplete_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id.as_str(), decoy_id.as_str());
    assert!(incomplete.iter().all(|entry| entry.id != operation.id));

    let recoverable =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(recoverable.len(), 1);
    assert_eq!(recoverable[0].id, operation.id);
    assert!(matches!(recoverable[0].state, StackOperationState::Failed { .. }));

    let aborted = ngg::stack_commands::abort_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        operation.id.as_str().to_string(),
        job(5),
    )
    .await
    .unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    let clean =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(clean.len(), 0);
    let backup_ref = format!(
        "{}{}/{}",
        git_engine::STACK_RESTACK_BACKUP_REF_PREFIX,
        operation.id.as_str(),
        BRANCH_B,
    );
    let tip = git(path, &["rev-parse", BRANCH_B]);
    git(path, &["update-ref", &backup_ref, &tip]);
    assert!(stack.nodes.len() >= 2);
    let mut trimmed = stack;
    trimmed.nodes.retain(|node| node.branch_name != BRANCH_B);
    trimmed.edges.retain(|edge| edge.child_branch != BRANCH_B);
    stack_test_ops::update_stack_impl(store.clone(), repo_path.clone(), trimmed).await.unwrap();
    let recovered =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, aborted.id);
    ngg::stack_commands::abort_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        aborted.id.as_str().to_string(),
        job(6),
    )
    .await
    .unwrap();
    let cleared = ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path)
        .await
        .unwrap();
    assert_eq!(cleared.len(), 0);
    assert_eq!(
        git2::Repository::open(path)
            .unwrap()
            .find_reference(&backup_ref)
            .err()
            .map(|error| error.code()),
        Some(git2::ErrorCode::NotFound)
    );
}

#[tokio::test]
async fn create_stack_persists_a_new_stack_and_rejects_recreation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let created =
        stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
            .await
            .unwrap();
    assert_eq!(created.id, stack.id);

    let fetched = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.id, stack.id);

    let duplicate = stack_test_ops::create_stack_impl(store, repo_path, stack).await.unwrap_err();
    assert!(matches!(duplicate.code, IpcErrorCode::Stack));
    assert!(matches!(
        duplicate.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::StackAlreadyExists })
    ));
    verify_named_stack_command_persists_selected_branches_and_rejects_duplicate_membership().await;
    verify_named_stack_command_rejects_invalid_names_and_unavailable_repositories().await;
}

async fn verify_named_stack_command_persists_selected_branches_and_rejects_duplicate_membership() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let created = ngg::stack_commands::create_stack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        " Delivery ".to_string(),
        TRUNK_BRANCH.to_string(),
        BRANCH_A.to_string(),
    )
    .await
    .unwrap();
    assert_eq!(created.display_name.as_deref(), Some("Delivery"));
    assert_eq!(created.trunk_branch, TRUNK_BRANCH);
    assert_eq!(created.nodes.len(), 1);
    assert_eq!(created.nodes[0].branch_name, BRANCH_A);
    assert_eq!(created.edges.len(), 1);
    assert_eq!(created.edges[0].parent_branch, TRUNK_BRANCH);

    let reloaded = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert_eq!(reloaded.stacks.len(), 1);
    assert_eq!(reloaded.stacks[0], created);

    let duplicate = ngg::stack_commands::create_stack_impl(
        None,
        store,
        repo_path,
        "Another".to_string(),
        TRUNK_BRANCH.to_string(),
        BRANCH_A.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(duplicate.code, IpcErrorCode::Stack);
    assert!(matches!(
        duplicate.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::BranchInTwoStacks })
    ));
}

async fn verify_named_stack_command_rejects_invalid_names_and_unavailable_repositories() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let invalid = ngg::stack_commands::create_stack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        " \n ".to_string(),
        TRUNK_BRANCH.to_string(),
        BRANCH_A.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(invalid.code, IpcErrorCode::Validation);
    let missing_branch = ngg::stack_commands::create_stack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        "Delivery".to_string(),
        TRUNK_BRANCH.to_string(),
        MISSING_INITIAL_BRANCH.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(missing_branch.code, IpcErrorCode::GitRefNotFound);
    let listed = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
        .await
        .unwrap();
    assert!(listed.stacks.is_empty());

    std::fs::remove_dir_all(path.join(GIT_DIRECTORY)).unwrap();
    let unavailable = ngg::stack_commands::create_stack_impl(
        None,
        store,
        repo_path,
        "Delivery".to_string(),
        TRUNK_BRANCH.to_string(),
        BRANCH_A.to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(unavailable.code, IpcErrorCode::RepositoryPathUnavailable);
}

#[tokio::test]
async fn update_stack_persists_changes_and_rejects_an_unknown_stack_id() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let before = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    move_branch_forward(path, BRANCH_B);
    stack.nodes.iter_mut().find(|node| node.branch_name == BRANCH_B).unwrap().tip_oid =
        git(path, &["rev-parse", BRANCH_B]);
    let updated =
        stack_test_ops::update_stack_impl(store.clone(), repo_path.clone(), stack.clone())
            .await
            .unwrap();
    assert_eq!(updated, stack);
    let fetched = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(fetched, stack);
    let after = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.created_at_unix_ms, before.created_at_unix_ms);

    let mut unknown = stack;
    unknown.id = StackId::new("ngg-374-unknown-stack".to_string());
    let missing = stack_test_ops::update_stack_impl(store, repo_path, unknown).await.unwrap_err();
    assert!(matches!(missing.code, IpcErrorCode::NotFound));
}

#[tokio::test]
async fn full_stack_update_preserves_a_concurrent_rename_in_the_ipc_response() {
    const DISPLAY_NAME: &str = "Concurrent title";

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();
    let renamed = ngg::stack_commands::update_stack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        Some(DISPLAY_NAME.to_string()),
    )
    .await
    .unwrap();
    assert_eq!(renamed.display_name.as_deref(), Some(DISPLAY_NAME));

    move_branch_forward(path, BRANCH_B);
    let mut stale_update = stack;
    let adopted_tip = git(path, &["rev-parse", BRANCH_B]);
    let node = stale_update.nodes.iter_mut().find(|node| node.branch_name == BRANCH_B).unwrap();
    node.tip_oid = adopted_tip.clone();
    let updated =
        ngg::stack_commands::update_stack_impl(None, store.clone(), repo_path, stale_update, None)
            .await
            .unwrap();
    assert_eq!(updated.display_name.as_deref(), Some(DISPLAY_NAME));
    assert_eq!(updated.nodes.len(), 2);
    assert_eq!(
        updated.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap().tip_oid,
        adopted_tip
    );

    let persisted = store
        .load_stack(updated.id.as_str().to_string(), updated.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.display_name.as_deref(), Some(DISPLAY_NAME));
}

#[tokio::test]
async fn stack_branch_summary_refuses_a_stale_stack_payload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let rows = ngg::stack_commands::read_stack_branch_summaries_impl(
        repo_path.clone(),
        stack.clone(),
        &store,
    )
    .await
    .unwrap();
    assert!(!stack.nodes.is_empty());
    assert_eq!(rows.len(), stack.nodes.len());

    let mut stale = stack;
    stale.trunk_branch = "stale-trunk".to_string();
    let error = ngg::stack_commands::read_stack_branch_summaries_impl(repo_path, stale, &store)
        .await
        .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Validation);
}

#[tokio::test]
async fn stack_branch_summary_reports_a_removed_worktree_as_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let stack = build_linear_two_node_stack(directory.path());
    enroll(directory.path());
    let repo_path = directory.path().to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    drop(directory);

    let error = ngg::stack_commands::read_stack_branch_summaries_impl(repo_path, stack, &store)
        .await
        .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
}

#[tokio::test]
async fn stack_branch_summary_reports_unopenable_repository_metadata_as_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let stack = build_linear_two_node_stack(directory.path());
    enroll(directory.path());
    let repo_path = directory.path().to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    std::fs::remove_dir_all(directory.path().join(GIT_DIRECTORY)).unwrap();

    let error = ngg::stack_commands::read_stack_branch_summaries_impl(repo_path, stack, &store)
        .await
        .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
}

#[tokio::test]
async fn delete_stack_removes_a_persisted_stack_and_rejects_an_unknown_stack_id() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();

    stack_test_ops::delete_stack_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();

    let missing = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap_err();
    assert!(matches!(missing.code, IpcErrorCode::NotFound));

    let redelete =
        stack_test_ops::delete_stack_impl(store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap_err();
    assert!(matches!(redelete.code, IpcErrorCode::NotFound));
}

#[tokio::test]
async fn typed_ipc_confirms_every_supported_foreign_import_without_changing_metadata() {
    let tools =
        [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler];
    let mut confirmed = Vec::new();
    for tool in tools {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let discovered = build_linear_two_node_stack(path);
        enroll(path);
        let metadata_paths = write_import_metadata(path, tool, false);
        let metadata_before = metadata_bytes(&metadata_paths);
        let repo_path = path.to_str().unwrap().to_string();
        let store_directory = tempfile::tempdir().unwrap();
        let store = sql_store_fixture(store_directory.path()).await;

        let mut existing = discovered;
        existing.id = StackId::new(EXISTING_IMPORT_STACK_ID.to_string());
        existing.nodes.retain(|node| node.branch_name == BRANCH_A);
        existing.edges.retain(|edge| edge.child_branch == BRANCH_A);
        assert_eq!(existing.nodes.len(), 1);
        assert_eq!(existing.edges.len(), 1);
        stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), existing.clone())
            .await
            .unwrap();

        let preview =
            ngg::stack_commands::preview_stack_import_impl(store.clone(), repo_path.clone(), tool)
                .await
                .unwrap()
                .expect("foreign metadata is present and importable");
        assert_eq!(preview.stacks.len(), 1, "{}", tool_label(tool));
        assert_eq!(preview.membership_choices.len(), 1, "{}", tool_label(tool));
        let offered = preview.membership_choices[0].clone();
        assert_eq!(offered.branch_name, BRANCH_A, "{}", tool_label(tool));
        assert_eq!(offered.existing_stack_id, existing.id, "{}", tool_label(tool));

        let moved_branch = format!("{BRANCH_A}{MOVED_BRANCH_SUFFIX}");
        assert!(
            preview.membership_choices.iter().all(|choice| choice.branch_name != moved_branch),
            "{}",
            tool_label(tool)
        );
        let stale = StackMembershipChoice { branch_name: moved_branch, ..offered.clone() };
        let refused = ngg::stack_commands::confirm_stack_import_impl(
            store.clone(),
            repo_path.clone(),
            tool,
            preview.clone(),
            vec![stale],
            gitvane_core::stack_import_binding::ImportProviderObservations {
                observations: Vec::new(),
                issues: Vec::new(),
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(refused.code, IpcErrorCode::Stack));
        assert!(matches!(
            refused.refusal,
            Some(IpcRefusal::Stack { reason: IpcStackRefusal::ForeignMembershipChoiceUnoffered })
        ));
        let unchanged =
            ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path.clone())
                .await
                .unwrap()
                .stacks;
        assert_eq!(unchanged.len(), 1, "{}", tool_label(tool));
        assert_eq!(unchanged[0].id, existing.id, "{}", tool_label(tool));

        let keep_existing =
            StackMembershipChoice { keep: StackMembershipKeep::Existing, ..offered };
        let outcome = ngg::stack_commands::confirm_stack_import_impl(
            store.clone(),
            repo_path.clone(),
            tool,
            preview.clone(),
            vec![keep_existing],
            gitvane_core::stack_import_binding::ImportProviderObservations {
                observations: Vec::new(),
                issues: Vec::new(),
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome.record.snapshot, preview.snapshot, "{}", tool_label(tool));
        assert_eq!(outcome.imported_stacks.len(), 1, "{}", tool_label(tool));
        assert!(outcome.rewritten_stacks.is_empty());
        assert!(outcome.removed_stack_ids.is_empty());
        assert_eq!(branch_names(&outcome.imported_stacks[0]), vec![BRANCH_B.to_string()]);

        let persisted = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path)
            .await
            .unwrap()
            .stacks;
        assert_eq!(persisted.len(), 2, "{}", tool_label(tool));
        let imported = persisted
            .iter()
            .find(|stack| stack.id == outcome.imported_stacks[0].id)
            .expect("the imported stack is persisted");
        assert_eq!(branch_names(imported), vec![BRANCH_B.to_string()]);
        assert!(matches!(imported.provenance, StackProvenance::Imported { .. }));
        let kept = persisted
            .iter()
            .find(|stack| stack.id == existing.id)
            .expect("the existing stack keeps its membership");
        assert_eq!(branch_names(kept), vec![BRANCH_A.to_string()]);
        assert_metadata_bytes_unchanged(&metadata_paths, &metadata_before);
        confirmed.push(tool);
    }

    let confirmed_tools: BTreeSet<_> = confirmed.iter().map(|tool| tool_label(*tool)).collect();
    assert_eq!(confirmed.len(), IMPORT_TOOL_COUNT);
    assert_eq!(confirmed_tools.len(), IMPORT_TOOL_COUNT);
    assert_eq!(confirmed_tools, ["GitButler", "Graphite", "gh-stack"].into_iter().collect());
}

#[tokio::test]
async fn provider_failures_reach_import_outcome_verification_issues() {
    let cases = [
        StackImportVerificationReason::RateLimited,
        StackImportVerificationReason::Unauthorized,
        StackImportVerificationReason::NotFound,
    ];
    assert!(!cases.is_empty());
    for reason in cases {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        build_linear_two_node_stack(path);
        enroll(path);
        let document = serde_json::json!({
            "schemaVersion": IMPORT_SCHEMA_VERSION,
            "stacks": [{
                "trunk": { "branch": TRUNK_BRANCH },
                "branches": [
                    { "branch": BRANCH_A, "pullRequest": { "number": IMPORT_HINT_REQUEST_NUMBER } },
                    { "branch": BRANCH_B },
                ],
            }],
        });
        let metadata = git_directory(path).join(GH_STACK_METADATA_FILE);
        std::fs::write(metadata, serde_json::to_vec(&document).unwrap()).unwrap();
        let repo_path = path.to_str().unwrap().to_string();
        let store_directory = tempfile::tempdir().unwrap();
        let store = sql_store_fixture(store_directory.path()).await;
        let preview = ngg::stack_commands::preview_stack_import_impl(
            store.clone(),
            repo_path.clone(),
            ForeignStackTool::GhStack,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(preview.binding_hints.len(), 1);
        let hint = preview.binding_hints[0].clone();
        assert_eq!(hint.branch_name, BRANCH_A);
        assert_eq!(hint.change_request_number, IMPORT_HINT_REQUEST_NUMBER);
        let outcome = ngg::stack_commands::confirm_stack_import_impl(
            store,
            repo_path,
            ForeignStackTool::GhStack,
            preview,
            Vec::new(),
            gitvane_core::stack_import_binding::ImportProviderObservations {
                observations: Vec::new(),
                issues: vec![StackImportVerificationIssue { hint: hint.clone(), reason }],
            },
        )
        .await
        .unwrap();
        assert!(!outcome.imported_stacks.is_empty());
        assert_eq!(
            outcome.verification_issues,
            vec![StackImportVerificationIssue { hint, reason }]
        );
    }
}

#[tokio::test]
async fn typed_ipc_import_refuses_unsupported_or_busy_graphite_and_gitbutler_metadata() {
    let tools = [ForeignStackTool::Graphite, ForeignStackTool::GitButler];
    let mut unsupported = Vec::new();
    let mut busy = Vec::new();
    for tool in tools {
        let unsupported_directory = tempfile::tempdir().unwrap();
        let unsupported_path = unsupported_directory.path();
        build_linear_two_node_stack(unsupported_path);
        enroll(unsupported_path);
        let metadata_paths = write_import_metadata(unsupported_path, tool, true);
        let metadata_before = metadata_bytes(&metadata_paths);
        let repo_path = unsupported_path.to_str().unwrap().to_string();
        let store_directory = tempfile::tempdir().unwrap();
        let store = sql_store_fixture(store_directory.path()).await;
        let refusal =
            ngg::stack_commands::preview_stack_import_impl(store.clone(), repo_path.clone(), tool)
                .await
                .unwrap_err();
        assert!(matches!(refusal.code, IpcErrorCode::Stack));
        assert!(matches!(
            refusal.refusal,
            Some(IpcRefusal::Stack { reason: IpcStackRefusal::ForeignSchemaUnsupported })
        ));
        let listed =
            ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path).await.unwrap();
        assert!(listed.stacks.is_empty());
        assert_eq!(listed.candidates.len(), 1);
        assert!(matches!(&listed.candidates[0].stack.provenance, StackProvenance::Native {}));
        assert_metadata_bytes_unchanged(&metadata_paths, &metadata_before);
        unsupported.push(tool);

        let busy_directory = tempfile::tempdir().unwrap();
        let busy_path = busy_directory.path();
        build_linear_two_node_stack(busy_path);
        enroll(busy_path);
        let mut metadata_paths = write_import_metadata(busy_path, tool, false);
        let sidecar = busy_sidecar(busy_path, tool);
        std::fs::write(&sidecar, b"pending frames").unwrap();
        metadata_paths.push(sidecar);
        let metadata_before = metadata_bytes(&metadata_paths);
        let repo_path = busy_path.to_str().unwrap().to_string();
        let store_directory = tempfile::tempdir().unwrap();
        let store = sql_store_fixture(store_directory.path()).await;
        let refusal =
            ngg::stack_commands::preview_stack_import_impl(store.clone(), repo_path.clone(), tool)
                .await
                .unwrap_err();
        assert!(matches!(refusal.code, IpcErrorCode::Stack));
        assert!(matches!(
            refusal.refusal,
            Some(IpcRefusal::Stack { reason: IpcStackRefusal::ForeignToolBusy })
        ));
        let listed =
            ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path).await.unwrap();
        assert!(listed.stacks.is_empty());
        assert_eq!(listed.candidates.len(), 1);
        assert!(matches!(&listed.candidates[0].stack.provenance, StackProvenance::Native {}));
        assert_metadata_bytes_unchanged(&metadata_paths, &metadata_before);
        busy.push(tool);
    }

    assert_eq!(unsupported.len(), tools.len());
    assert_eq!(busy.len(), tools.len());
}

#[tokio::test]
async fn reconcile_stack_reports_in_sync_tips_and_rejects_a_repository_identity_mismatch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    let reconciliations =
        ngg::stack_commands::reconcile_stack_impl(repo_path.clone(), stack.clone()).await.unwrap();
    assert_eq!(stack.nodes.len(), 2);
    assert_eq!(reconciliations.len(), stack.nodes.len());
    assert!(
        reconciliations
            .iter()
            .all(|reconciliation| matches!(reconciliation.outcome, StackNodeOutcome::InSync))
    );

    let mut mismatched = stack;
    mismatched.repository_identity = TEST_IDENTITY.to_string();
    let error = ngg::stack_commands::reconcile_stack_impl(repo_path, mismatched).await.unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert!(matches!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RepositoryIdentityMismatch })
    ));
}

#[tokio::test]
async fn get_stack_provider_projection_projects_the_stack_and_rejects_a_repository_identity_mismatch()
 {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    for entry in stack.nodes.iter_mut() {
        let change_request_number = match entry.branch_name.as_str() {
            BRANCH_A => 1u64,
            BRANCH_B => 2u64,
            other => panic!("unexpected fixture branch {other}"),
        };
        entry.provider_binding = Some(StackProviderBinding {
            provider: ProviderKind::GitHub,
            account_id: "account-1".to_string(),
            remote_repository_id: "remote-1".to_string(),
            source_repository_id: None,
            change_request_number,
            last_seen_head_oid: entry.tip_oid.clone(),
            target_branch: TRUNK_BRANCH.to_string(),
            state: ProviderRequestState::Open,
        });
    }

    let projection =
        ngg::stack_commands::get_stack_provider_projection_impl(repo_path.clone(), stack.clone())
            .await
            .unwrap();
    assert_eq!(projection.stack_id, stack.id);
    assert_eq!(projection.native_chains.len(), 1);
    assert_eq!(
        projection.native_chains[0].bottom_to_top_branches,
        vec![BRANCH_A.to_string(), BRANCH_B.to_string()]
    );
    assert_eq!(projection.base_chains, Vec::new());
    assert_eq!(projection.unprojected_edges, Vec::new());
    assert_eq!(projection.rejected_overrides, Vec::new());
    let mut bases: Vec<(String, String)> = projection
        .change_request_bases
        .iter()
        .map(|base| (base.branch_name.clone(), base.target_branch.clone()))
        .collect();
    bases.sort();
    assert_eq!(
        bases,
        vec![
            (BRANCH_A.to_string(), TRUNK_BRANCH.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string()),
        ]
    );

    let mut mismatched = stack;
    mismatched.repository_identity = TEST_IDENTITY.to_string();
    let error = ngg::stack_commands::get_stack_provider_projection_impl(repo_path, mismatched)
        .await
        .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert!(matches!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RepositoryIdentityMismatch })
    ));
}

// see NGG-453: gate_open must come from the repository, so the same stack
// record is read twice with only the trunk changing in between.
#[tokio::test]
async fn get_stack_navigation_view_derives_the_join_gate_from_the_repository() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_join_stack(path);
    assert_eq!(stack.nodes.len(), JOIN_STACK_NODE_COUNT);
    assert_eq!(stack.edges.iter().filter(|edge| !edge.primary).count(), JOIN_SECONDARY_EDGE_COUNT);
    let repo_path = path.to_str().unwrap().to_string();
    common::initialize_desktop_workers();

    let ungranted = ngg::stack_commands::get_stack_navigation_view_impl(
        repo_path.clone(),
        stack.clone(),
        BRANCH_B.to_string(),
    )
    .await
    .unwrap_err();
    assert!(matches!(ungranted.code, IpcErrorCode::RepositoryNotInSession));

    enroll(path);

    let blocked = ngg::stack_commands::get_stack_navigation_view_impl(
        repo_path.clone(),
        stack.clone(),
        BRANCH_B.to_string(),
    )
    .await
    .unwrap();
    assert_eq!(blocked.stack_id, stack.id);
    assert_eq!(usize::try_from(blocked.position.count).unwrap(), stack.nodes.len());
    assert_eq!(
        blocked.parents.iter().map(|link| link.branch_name.as_str()).collect::<Vec<&str>>(),
        vec![BRANCH_A]
    );
    let blocked_join = blocked.join.expect("the join node carries a join");
    assert_eq!(
        blocked_join
            .secondary_parents
            .iter()
            .map(|link| link.branch_name.as_str())
            .collect::<Vec<&str>>(),
        vec![BRANCH_C]
    );
    assert!(!blocked_join.gate_open);

    let linear = ngg::stack_commands::get_stack_navigation_view_impl(
        repo_path.clone(),
        stack.clone(),
        BRANCH_A.to_string(),
    )
    .await
    .unwrap();
    assert!(linear.join.is_none());

    git(path, &["merge", "--no-ff", "-m", "trunk takes c", BRANCH_C]);

    let opened = ngg::stack_commands::get_stack_navigation_view_impl(
        repo_path.clone(),
        stack.clone(),
        BRANCH_B.to_string(),
    )
    .await
    .unwrap();
    let opened_join = opened.join.expect("the join node still carries a join");
    assert_eq!(opened_join.secondary_parents, blocked_join.secondary_parents);
    assert!(opened_join.gate_open);

    let mut mismatched = stack;
    mismatched.repository_identity = TEST_IDENTITY.to_string();
    let error = ngg::stack_commands::get_stack_navigation_view_impl(
        repo_path,
        mismatched,
        BRANCH_B.to_string(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert!(matches!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RepositoryIdentityMismatch })
    ));
}

#[tokio::test]
async fn detect_stack_merge_reports_not_merged_and_rejects_a_fork_that_is_not_an_ancestor() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    let branch_a_tip = git(path, &["rev-parse", BRANCH_A]);
    let branch_b_tip = git(path, &["rev-parse", BRANCH_B]);
    let trunk_tip = git(path, &["rev-parse", TRUNK_BRANCH]);

    let detection = ngg::stack_commands::detect_stack_merge_impl(
        repo_path.clone(),
        branch_a_tip.clone(),
        branch_a_tip.clone(),
        trunk_tip.clone(),
        StackMergeProviderHint::Unknown,
    )
    .await
    .unwrap();
    assert!(matches!(detection, StackMergeDetection::NotMerged));

    let error = ngg::stack_commands::detect_stack_merge_impl(
        repo_path,
        branch_a_tip,
        branch_b_tip,
        trunk_tip,
        StackMergeProviderHint::Unknown,
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ForkNotAncestorOfParentTip })
    );
}

#[tokio::test]
async fn reparent_stack_onto_merged_upstream_rewrites_the_parent_and_rejects_unmerged_detections() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 1).unwrap())
        .await
        .unwrap();
    let edge = stack.edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap().clone();
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    let branch_a_tip = git(path, &["rev-parse", BRANCH_A]);
    let merged = StackMergeDetection::Merged {
        merge_kind: StackMergeKind::MergeCommit,
        matched: Vec::new(),
    };

    // see NGG-428: BRANCH_A is not merged into the trunk here, so a caller that
    // supplies a Merged detection is refused on the repository state, not on
    // the strength of its own argument.
    let forged = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        TRUNK_BRANCH.to_string(),
        branch_a_tip.clone(),
        merged.clone(),
    )
    .await
    .unwrap_err();
    assert!(matches!(forged.code, IpcErrorCode::Stack));
    assert_eq!(
        forged.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentDetectionMismatch })
    );

    let error = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        TRUNK_BRANCH.to_string(),
        branch_a_tip.clone(),
        StackMergeDetection::NotMerged,
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, IpcErrorCode::Stack));
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentRequiresMergedDetection })
    );

    let missing_branch_error = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        "does-not-exist".to_string(),
        branch_a_tip.clone(),
        StackMergeDetection::Merged {
            merge_kind: StackMergeKind::MergeCommit,
            matched: Vec::new(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(missing_branch_error.code, IpcErrorCode::Stack));
    assert_eq!(
        missing_branch_error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentTargetBranchNotFound })
    );

    let invalid_branch_error = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        "refs/heads/broken".to_string(),
        branch_a_tip.clone(),
        StackMergeDetection::Merged {
            merge_kind: StackMergeKind::MergeCommit,
            matched: Vec::new(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(invalid_branch_error.code, IpcErrorCode::Stack));
    assert_eq!(
        invalid_branch_error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentTargetBranchInvalid })
    );

    let empty_branch_error = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        String::new(),
        branch_a_tip.clone(),
        StackMergeDetection::Merged {
            merge_kind: StackMergeKind::MergeCommit,
            matched: Vec::new(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(empty_branch_error.code, IpcErrorCode::Stack);
    assert_eq!(
        empty_branch_error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentTargetBranchEmpty })
    );

    let unchanged = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unchanged, gitvane_core::stack_convert::stack_to_stored(&stack, 1, 1).unwrap());
    let mut stale_edge = edge.clone();
    stale_edge.fork_oid = UNKNOWN_COMMIT_OID.to_string();
    let stale = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        stale_edge,
        TRUNK_BRANCH.to_string(),
        branch_a_tip.clone(),
        merged.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        stale.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentEdgeMismatch })
    );
    let after_stale = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_stale, unchanged);

    git(path, &["merge", "--no-ff", BRANCH_A, "-m", "merge a into the trunk"]);
    let reparented = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge,
        TRUNK_BRANCH.to_string(),
        branch_a_tip,
        merged,
    )
    .await
    .unwrap();
    let persisted =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap();
    assert_eq!(persisted, reparented);
    assert_eq!(persisted.edges.len(), stack.edges.len());
    let reparented_edge =
        persisted.edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap();
    assert_eq!(reparented_edge.parent_branch, TRUNK_BRANCH);
}

// see NGG-428: GitHub and GitLab delete the branch once the merge lands, so
// the recorded tip is the only parent state left and the reparent must stand.
#[tokio::test]
async fn reparent_stack_onto_merged_upstream_accepts_a_parent_deleted_after_its_merge() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 1).unwrap())
        .await
        .unwrap();
    let edge = stack.edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap().clone();
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let branch_a_tip = git(path, &["rev-parse", BRANCH_A]);
    git(path, &["merge", "--no-ff", BRANCH_A, "-m", "merge a into the trunk"]);
    git(path, &["branch", "-D", BRANCH_A]);

    let reparented = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        TRUNK_BRANCH.to_string(),
        branch_a_tip,
        StackMergeDetection::Merged {
            merge_kind: StackMergeKind::MergeCommit,
            matched: Vec::new(),
        },
    )
    .await
    .unwrap();
    let persisted =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap();
    assert_eq!(persisted, reparented);
    assert_eq!(persisted.edges.len(), stack.edges.len());
    let reparented_edge =
        persisted.edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap();
    assert_eq!(reparented_edge.parent_branch, TRUNK_BRANCH);
}

// see NGG-428: a gone parent whose work never reached the trunk is a refusal
// of its own, told apart from a recorded tip the repository cannot read.
#[tokio::test]
async fn reparent_stack_onto_merged_upstream_refuses_a_deleted_parent_that_never_merged() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    store
        .write_stack(gitvane_core::stack_convert::stack_to_stored(&stack, 1, 1).unwrap())
        .await
        .unwrap();
    let edge = stack.edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap().clone();
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let branch_a_tip = git(path, &["rev-parse", BRANCH_A]);
    git(path, &["branch", "-D", BRANCH_A]);
    let merged = StackMergeDetection::Merged {
        merge_kind: StackMergeKind::MergeCommit,
        matched: Vec::new(),
    };

    let unmerged = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        TRUNK_BRANCH.to_string(),
        branch_a_tip,
        merged.clone(),
    )
    .await
    .unwrap_err();
    assert_eq!(unmerged.code, IpcErrorCode::Stack);
    assert_eq!(
        unmerged.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentParentBranchGoneUnmerged })
    );

    let unverifiable = ngg::stack_commands::reparent_stack_onto_merged_upstream_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
        edge.clone(),
        TRUNK_BRANCH.to_string(),
        UNKNOWN_COMMIT_OID.to_string(),
        merged,
    )
    .await
    .unwrap_err();
    assert_eq!(unverifiable.code, IpcErrorCode::Stack);
    assert_eq!(
        unverifiable.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::ReparentRecordedParentTipUnverifiable })
    );
}

#[tokio::test]
async fn paused_restack_refuses_stack_edits_and_delete_then_aborts_every_branch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    init_repo_with_trunk_file(path);
    git(path, &["checkout", "-b", BRANCH_A]);
    write_file(path, "a.txt", "a\n");
    commit_all(path, "clean branch");
    git(path, &["checkout", TRUNK_BRANCH]);
    git(path, &["checkout", "-b", BRANCH_B]);
    write_file(path, TRUNK_FILE, "branch edit\n");
    commit_all(path, "conflicting branch");
    git(path, &["checkout", TRUNK_BRANCH]);
    let stack = Stack {
        id: StackId::new("paused-fanout".to_string()),
        repository_identity: git_engine::repository_identity(path.to_str().unwrap())
            .unwrap()
            .to_str()
            .unwrap()
            .to_string(),
        trunk_branch: TRUNK_BRANCH.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: shared_types::StackProvenance::Native {},
        nodes: [BRANCH_A, BRANCH_B]
            .into_iter()
            .map(|branch| shared_types::StackNode {
                branch_name: branch.to_string(),
                tip_oid: git(path, &["rev-parse", branch]),
                provider_binding: None,
            })
            .collect(),
        edges: [BRANCH_A, BRANCH_B]
            .into_iter()
            .map(|branch| StackEdge {
                child_branch: branch.to_string(),
                parent_branch: TRUNK_BRANCH.to_string(),
                fork_oid: git(path, &["rev-parse", TRUNK_BRANCH]),
                primary: true,
            })
            .collect(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    assert_eq!(stack.nodes.len(), 2);
    let original_a = git(path, &["rev-parse", BRANCH_A]);
    let original_b = git(path, &["rev-parse", BRANCH_B]);
    enroll(path);
    advance_trunk(path, "trunk moved\n", "conflicting trunk");
    let repo_path = path.to_str().unwrap().to_string();
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(10),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));
    let applied_a = git(path, &["rev-parse", BRANCH_A]);
    assert_ne!(applied_a, original_a);
    let backups =
        git(path, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/ngg/stack/"]);
    assert!(!backups.is_empty());
    let mut edited = stack.clone();
    edited.nodes.retain(|node| node.branch_name != BRANCH_A);
    edited.edges.retain(|edge| edge.child_branch != BRANCH_A);
    let update = stack_test_ops::update_stack_impl(store.clone(), repo_path.clone(), edited)
        .await
        .unwrap_err();
    assert_eq!(update.code, IpcErrorCode::Stack);
    assert!(matches!(
        update.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::IncompleteOperationsBlockWrite })
    ));
    assert!(update.message.contains("incomplete operations"));
    let deletion = stack_test_ops::delete_stack_impl(
        store.clone(),
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap_err();
    assert_eq!(deletion.code, IpcErrorCode::Stack);
    assert!(matches!(
        deletion.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::IncompleteOperationsBlockDelete })
    ));
    assert!(deletion.message.contains("incomplete operations"));
    assert_eq!(git(path, &["rev-parse", BRANCH_A]), applied_a);
    assert_eq!(
        git(path, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/ngg/stack/"]),
        backups
    );
    assert_eq!(
        ngg::stack_commands::get_stack_impl(
            &store,
            repo_path.clone(),
            stack.id.as_str().to_string(),
        )
        .await
        .unwrap(),
        stack
    );
    let aborted = ngg::stack_commands::abort_stack_restack_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(11),
    )
    .await
    .unwrap();
    assert!(matches!(aborted.state, StackOperationState::Aborted));
    assert_eq!(git(path, &["rev-parse", BRANCH_A]), original_a);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), original_b);
    assert!(git(path, &["for-each-ref", "refs/ngg/stack/"]).is_empty());
}

#[tokio::test]
async fn apply_refuses_overlapping_stack_membership_without_persisting_the_other_stack() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();
    let mut other = stack.clone();
    other.id = StackId::new("other-stack".to_string());
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), other.clone())
        .await
        .unwrap();
    let error = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        other.clone(),
        preview,
        job(12),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::BranchInTwoStacks })
    );
    assert!(
        store
            .load_stack(other.id.as_str().to_string(), other.repository_identity)
            .await
            .unwrap()
            .is_none()
    );
    let before = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity.clone())
        .await
        .unwrap()
        .unwrap();
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();
    ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path,
        stack.clone(),
        preview,
        job(13),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    let after = store
        .load_stack(stack.id.as_str().to_string(), stack.repository_identity)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.created_at_unix_ms, before.created_at_unix_ms);
}

#[tokio::test]
async fn startup_recovery_scan_counts_paused_and_crash_orphaned_operations_once_per_repository() {
    common::initialize_desktop_workers();
    let sql_store_directory = tempfile::tempdir().unwrap();
    let sql_store = sql_store_fixture(sql_store_directory.path()).await;

    let unavailable_directory = tempfile::tempdir().unwrap();
    let unavailable_identity =
        ngg::ipc::dispatch::repository_identity_from_directory(unavailable_directory.path())
            .unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        unavailable_identity.as_str(),
        unavailable_directory.path().to_str().unwrap(),
    )
    .unwrap();

    let paused_directory = tempfile::tempdir().unwrap();
    let paused_path = paused_directory.path();
    let stack = build_conflicting_two_node_stack(paused_path);
    enroll(paused_path);
    let paused_identity =
        ngg::ipc::dispatch::repository_identity_from_directory(paused_path).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        paused_identity.as_str(),
        paused_path.to_str().unwrap(),
    )
    .unwrap();
    assert_eq!(
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui)
            .unwrap()
            .grants
            .len(),
        2
    );

    let repo_path = paused_path.to_str().unwrap().to_string();
    let operation_identity =
        git_engine::repository_identity(&repo_path).unwrap().to_str().unwrap().to_string();
    assert_ne!(operation_identity, paused_identity.as_str());
    advance_trunk(paused_path, "trunk moved\n", "trunk moves conflictingly");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        sql_store.clone(),
        repo_path,
        stack,
        preview,
        job(900),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));

    for state in [
        store::StackOperationStateRecord::Planned,
        store::StackOperationStateRecord::Running,
        store::StackOperationStateRecord::Aborted,
    ] {
        sql_store
            .begin_stack_operation(store::StackOperationRecord {
                id: store::RecordId::generate().unwrap(),
                stack_id: "crash-orphaned-stack".to_string(),
                repository_identity: operation_identity.clone(),
                kind: store::StoredStackOperationKind::Restack,
                state,
                steps: Vec::new(),
                merge_base_collapses: Vec::new(),
                created_at_unix_ms: 0,
                updated_at_unix_ms: 0,
            })
            .await
            .unwrap();
    }

    let restored = ngg::ipc::seed_repository_scope(&sql_store).unwrap();
    assert_eq!(restored.restored, 1);
    assert_eq!(restored.unavailable, 1);
    let seed = ngg::ipc::recover_stack_operations(&sql_store).await.unwrap();

    assert_eq!(seed.repositories_scanned, 1);
    assert_eq!(seed.repositories_unavailable, 1);
    assert_eq!(seed.repositories_with_recoverable, 1);
    assert_eq!(seed.recoverable_operations, 3);
}

#[tokio::test]
async fn startup_recovery_scan_reports_a_git_probe_failure_and_continues() {
    common::initialize_desktop_workers();
    let store_directory = tempfile::tempdir().unwrap();
    let sql_store = sql_store_fixture(store_directory.path()).await;
    let broken_directory = tempfile::tempdir().unwrap();
    let broken_path = broken_directory.path();
    let broken_stack = build_linear_two_node_stack(broken_path);
    enroll(broken_path);
    let broken_identity =
        ngg::ipc::dispatch::repository_identity_from_directory(broken_path).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        broken_identity.as_str(),
        broken_path.to_str().unwrap(),
    )
    .unwrap();
    stack_test_ops::create_stack_impl(
        sql_store.clone(),
        broken_path.to_str().unwrap().to_string(),
        broken_stack.clone(),
    )
    .await
    .unwrap();
    let broken_operation_id = store::RecordId::generate().unwrap();
    sql_store
        .begin_stack_operation(store::StackOperationRecord {
            id: broken_operation_id.clone(),
            stack_id: broken_stack.id.as_str().to_string(),
            repository_identity: broken_stack.repository_identity,
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Aborted,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();
    let broken_ref = format!(
        "{}{}/{}",
        git_engine::STACK_RESTACK_BACKUP_REF_PREFIX,
        broken_operation_id.as_str(),
        BRANCH_A,
    );
    git(broken_path, &["symbolic-ref", &broken_ref, "refs/heads/main"]);

    let healthy_directory = tempfile::tempdir().unwrap();
    let healthy_path = healthy_directory.path();
    let healthy_stack = build_linear_two_node_stack(healthy_path);
    enroll(healthy_path);
    let healthy_identity =
        ngg::ipc::dispatch::repository_identity_from_directory(healthy_path).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        healthy_identity.as_str(),
        healthy_path.to_str().unwrap(),
    )
    .unwrap();
    let healthy_operation_id = store::RecordId::generate().unwrap();
    sql_store
        .begin_stack_operation(store::StackOperationRecord {
            id: healthy_operation_id,
            stack_id: healthy_stack.id.as_str().to_string(),
            repository_identity: healthy_stack.repository_identity,
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Planned,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();

    let seed = ngg::ipc::recover_stack_operations(&sql_store).await.unwrap();

    assert_eq!(seed.repositories_scanned, 2);
    assert_eq!(seed.repositories_failed, 1);
    assert_eq!(seed.repositories_with_recoverable, 1);
    assert_eq!(seed.recoverable_operations, 1);
}

#[tokio::test]
async fn startup_recovery_scan_counts_a_repository_that_no_longer_opens_as_unavailable() {
    common::initialize_desktop_workers();
    let store_directory = tempfile::tempdir().unwrap();
    let sql_store = sql_store_fixture(store_directory.path()).await;
    let repository_directory = tempfile::tempdir().unwrap();
    let repository_path = repository_directory.path();
    let _stack = build_linear_two_node_stack(repository_path);
    enroll(repository_path);
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(repository_path).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        identity.as_str(),
        repository_path.to_str().unwrap(),
    )
    .unwrap();
    let head = repository_path.join(GIT_DIRECTORY).join(GIT_HEAD_FILE);
    std::fs::remove_file(head).unwrap();

    let seed = ngg::ipc::recover_stack_operations(&sql_store).await.unwrap();
    assert_eq!(seed.repositories_scanned + seed.repositories_unavailable, 1);
    assert_eq!(seed.repositories_unavailable, 1);
    assert_eq!(seed.repositories_failed, 0);
    assert_eq!(seed.repositories_with_recoverable, 0);
    assert_eq!(seed.recoverable_operations, 0);
    assert_eq!(
        seed.unavailable_reasons,
        vec![shared_types::RepositoryUnavailableReason::InvalidRepository]
    );
}

// see NGG-419: restore_stack_backup had no IPC coverage, so a wrong
// StackRejection -> IpcStackRefusal mapping could reach the frontend
// unnoticed. Fixtures below drive every RestackRestore* refusal through
// the store-backed harness, not through a hand-built engine operation.

async fn completed_linear_restack(
    job_sequence: u32,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    Arc<store::SqlStore>,
    String,
    Stack,
    shared_types::StackOperation,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves for a restore fixture");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(job_sequence),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(
        matches!(operation.state, StackOperationState::Completed),
        "fixture restack must complete cleanly: {:?}",
        operation.state
    );

    (directory, store_directory, store, repo_path, stack, operation)
}

#[tokio::test]
async fn list_stack_restore_points_maps_store_and_stack_state_with_write_time() {
    let (directory, _store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(72).await;
    let listed =
        ngg::stack_commands::list_stack_restore_points_impl(store.clone(), repo_path.clone())
            .await
            .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].operation_id, operation.id);
    assert_eq!(listed[0].stack_id, Some(stack.id.clone()));
    assert_eq!(listed[0].written_at_unix_ms, Some(operation.updated_at_unix_ms));
    assert_eq!(listed[0].status, StackRestorePointStatus::Restorable);

    git(directory.path(), &["branch", "-D", BRANCH_B]);
    let changed =
        ngg::stack_commands::list_stack_restore_points_impl(store.clone(), repo_path.clone())
            .await
            .unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(
        changed[0].status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::BranchMissing }
    );

    let repository_identity =
        git_engine::repository_identity(&repo_path).unwrap().to_str().unwrap().to_string();
    assert!(store.delete_stack(stack.id.as_str().to_string(), repository_identity).await.unwrap());
    let missing_stack =
        ngg::stack_commands::list_stack_restore_points_impl(store.clone(), repo_path.clone())
            .await
            .unwrap();
    assert_eq!(missing_stack.len(), 1);
    assert_eq!(
        missing_stack[0].status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackUnavailable }
    );

    let empty_directory = tempfile::tempdir().unwrap();
    let empty_store = sql_store_fixture(empty_directory.path()).await;
    let missing_operation =
        ngg::stack_commands::list_stack_restore_points_impl(empty_store, repo_path).await.unwrap();
    assert_eq!(missing_operation.len(), 1);
    assert_eq!(
        missing_operation[0].status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::OperationUnavailable }
    );
}

// see NGG-430: a well-formed restore ref whose operation id is not a store
// record id lists as invalidRef instead of failing the whole listing.
#[tokio::test]
async fn list_stack_restore_points_marks_a_non_record_operation_id_as_invalid_ref() {
    let (directory, _store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(140).await;
    let foreign_ref = format!(
        "{}{NON_RECORD_RESTORE_OPERATION_ID}/{BRANCH_A}",
        git_engine::STACK_RESTACK_RESTORE_REF_PREFIX
    );
    let tip = git(directory.path(), &["rev-parse", BRANCH_A]);
    git(directory.path(), &["update-ref", &foreign_ref, &tip]);

    let listed =
        ngg::stack_commands::list_stack_restore_points_impl(store.clone(), repo_path.clone())
            .await
            .unwrap();

    assert_eq!(listed.len(), 2);
    let foreign = listed
        .iter()
        .find(|point| point.operation_id.as_str() == NON_RECORD_RESTORE_OPERATION_ID)
        .unwrap();
    assert_eq!(foreign.stack_id, None);
    assert_eq!(foreign.written_at_unix_ms, None);
    assert_eq!(foreign.branches.len(), 1);
    assert_eq!(foreign.branches[0].branch_name, BRANCH_A);
    assert_eq!(foreign.branches[0].target_oid, tip);
    assert_eq!(
        foreign.status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::InvalidRef }
    );
    let recorded = listed.iter().find(|point| point.operation_id == operation.id).unwrap();
    assert_eq!(recorded.status, StackRestorePointStatus::Restorable);
}

#[tokio::test]
async fn restore_stack_backup_replays_the_original_tips_and_reports_the_dto_shape() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let original_a = git(path, &["rev-parse", BRANCH_A]);
    let original_b = git(path, &["rev-parse", BRANCH_B]);

    advance_trunk(path, "trunk moved\n", "trunk moves for the restore happy path");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(40),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Completed));
    let reverted_a = git(path, &["rev-parse", BRANCH_A]);
    let reverted_b = git(path, &["rev-parse", BRANCH_B]);
    assert_ne!(reverted_a, original_a);
    assert_ne!(reverted_b, original_b);

    let restored = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path.clone(),
        operation.id.as_str().to_string(),
        job(41),
    )
    .await
    .unwrap();

    assert_eq!(restored.operation_id, operation.id);
    assert_eq!(restored.stack_id, stack.id);
    assert_eq!(restored.restored_refs.len(), stack.nodes.len());

    let entry_a =
        restored.restored_refs.iter().find(|entry| entry.branch_name == BRANCH_A).unwrap();
    assert_eq!(entry_a.ref_name, format!("refs/heads/{BRANCH_A}"));
    assert_eq!(entry_a.restored_oid, original_a);
    assert_eq!(entry_a.reverted_oid, reverted_a);

    let entry_b =
        restored.restored_refs.iter().find(|entry| entry.branch_name == BRANCH_B).unwrap();
    assert_eq!(entry_b.ref_name, format!("refs/heads/{BRANCH_B}"));
    assert_eq!(entry_b.restored_oid, original_b);
    assert_eq!(entry_b.reverted_oid, reverted_b);

    assert_eq!(git(path, &["rev-parse", BRANCH_A]), original_a);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), original_b);
}

#[tokio::test]
async fn restore_stack_backup_refuses_an_operation_that_has_not_finished() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly for restore");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack,
        preview,
        job(50),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Paused { .. }));

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(51),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreOperationUnfinished })
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_an_operation_that_is_not_a_restack() {
    let (_directory, _store_directory, store, repo_path, stack, _operation) =
        completed_linear_restack(60).await;
    let repository_identity =
        git_engine::repository_identity(&repo_path).unwrap().to_str().unwrap().to_string();
    let decoy_id = store::RecordId::generate().unwrap();
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: decoy_id.clone(),
            stack_id: stack.id.as_str().to_string(),
            repository_identity,
            kind: store::StoredStackOperationKind::Submit,
            state: store::StackOperationStateRecord::Completed,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        decoy_id.as_str().to_string(),
        job(61),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreOperationMismatch })
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_while_another_operation_on_the_stack_is_in_flight() {
    let (_directory, _store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(70).await;
    let repository_identity =
        git_engine::repository_identity(&repo_path).unwrap().to_str().unwrap().to_string();
    let running_id = store::RecordId::generate().unwrap();
    store
        .begin_stack_operation(store::StackOperationRecord {
            id: running_id.clone(),
            stack_id: stack.id.as_str().to_string(),
            repository_identity,
            kind: store::StoredStackOperationKind::Restack,
            state: store::StackOperationStateRecord::Running,
            steps: Vec::new(),
            merge_base_collapses: Vec::new(),
            created_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        })
        .await
        .unwrap();

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(71),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreOperationInFlight })
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_a_branch_deleted_after_the_restack() {
    let (directory, _store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(80).await;
    let path = directory.path();
    git(path, &["branch", "-D", BRANCH_B]);

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(81),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreBranchMissing })
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_a_tip_that_diverged_after_the_restack() {
    let (directory, _store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(90).await;
    let path = directory.path();
    move_branch_forward(path, BRANCH_B);

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(91),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreTipDiverged })
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_a_stack_whose_membership_changed_since_the_restack() {
    let (_directory, _store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(100).await;
    let mut trimmed = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();
    trimmed.nodes.retain(|node| node.branch_name != BRANCH_B);
    trimmed.edges.retain(|edge| edge.child_branch != BRANCH_B);
    stack_test_ops::update_stack_impl(store.clone(), repo_path.clone(), trimmed).await.unwrap();

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(101),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreStackChanged })
    );
}

// see NGG-593/NGG-501: an operation begun before migration 38 (or one whose
// snapshot rows were otherwise lost) has no restore-edge snapshot, and
// restore must refuse it exactly like a changed stack.
#[tokio::test]
async fn restore_stack_backup_refuses_an_operation_with_no_restore_edge_snapshot() {
    let (_directory, store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(700).await;

    let connection =
        Connection::open(store_directory.path().join(store::SQL_DATABASE_FILE_NAME)).unwrap();
    let deleted = connection
        .execute(
            "DELETE FROM stack_operation_restore_edge WHERE operation_id = ?1",
            params![operation.id.as_str()],
        )
        .unwrap();
    assert!(deleted > 0);

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(701),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestoreStackChanged })
    );
}

// see NGG-593/NGG-501: the listing must refuse exactly what restore refuses,
// so a missing restore-edge snapshot must not list as Restorable either.
#[tokio::test]
async fn list_stack_restore_points_refuses_an_operation_with_no_restore_edge_snapshot() {
    let (_directory, store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(710).await;

    let connection =
        Connection::open(store_directory.path().join(store::SQL_DATABASE_FILE_NAME)).unwrap();
    let deleted = connection
        .execute(
            "DELETE FROM stack_operation_restore_edge WHERE operation_id = ?1",
            params![operation.id.as_str()],
        )
        .unwrap();
    assert!(deleted > 0);

    let listed =
        ngg::stack_commands::list_stack_restore_points_impl(store.clone(), repo_path.clone())
            .await
            .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].operation_id, operation.id);
    assert_eq!(
        listed[0].status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged }
    );
}

#[tokio::test]
async fn restore_stack_backup_refuses_a_missing_restore_point() {
    let (directory, _store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(120).await;
    let path = directory.path();
    let restore_ref = format!("refs/ngg/stack-restore/{}/{BRANCH_B}", operation.id.as_str());
    git(path, &["update-ref", "-d", &restore_ref]);

    let refused = ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(121),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, IpcErrorCode::Stack);
    assert_eq!(
        refused.refusal,
        Some(IpcRefusal::Stack { reason: IpcStackRefusal::RestackRestorePointMissing })
    );
}

// see NGG-419 item 3: restore_stack_backup has no dedicated policy table;
// it shares the per-repository MutationAdmission gate that every
// run_repository_stack_mutation caller queues behind.
#[tokio::test]
async fn restore_stack_backup_queues_behind_an_in_flight_repository_mutation() {
    let (_directory, _store_directory, store, repo_path, _stack, operation) =
        completed_linear_restack(130).await;

    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(ngg::ipc::dispatch::run_repository_stack_mutation(
        None,
        repo_path.clone(),
        None,
        move |_, _| -> shared_errors::Result<()> {
            started.send(()).unwrap();
            wait.recv().unwrap();
            Ok(())
        },
    ));
    ready.await.unwrap();

    let mut restore = tokio::spawn(ngg::stack_commands::restore_stack_backup_impl(
        None,
        store,
        repo_path,
        operation.id.as_str().to_string(),
        job(131),
    ));

    let still_queued = tokio::time::timeout(Duration::from_millis(300), &mut restore).await;
    assert!(
        still_queued.is_err(),
        "restore_stack_backup must queue behind the in-flight mutation, not run concurrently"
    );

    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
    let restored = restore.await.unwrap().unwrap();
    assert_eq!(restored.operation_id, operation.id);
}

// see NGG-593: trunk advancing between a pause and its continue must not
// fail a completed, already-published restack on a stale fork comparison.
#[tokio::test]
async fn continue_recomputes_fork_oid_from_merge_base_when_trunk_advances_while_paused() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves ahead of the stack");
    let paused_trunk_tip = git(path, &["rev-parse", TRUNK_BRANCH]);

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    stack_test_ops::create_stack_impl(store.clone(), repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let apply_job = job(200);
    let source: &'static CancelAtBoundary = Box::leak(Box::new(CancelAtBoundary {
        boundaries: AtomicU32::new(FIRST_BOUNDARY),
        request: JobCancelRequest {
            job: apply_job.clone(),
            reason: JobCancellationReason::RequestedByUser,
        },
        phases: Mutex::new(Vec::new()),
    }));

    ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        apply_job,
        source,
    )
    .await
    .unwrap_err();

    let recoverable =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(recoverable.len(), 1);

    advance_trunk(path, "trunk moved again\n", "trunk moves further while paused");
    let advanced_trunk_tip = git(path, &["rev-parse", TRUNK_BRANCH]);
    assert_ne!(advanced_trunk_tip, paused_trunk_tip);

    let resumed = ngg::stack_commands::continue_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        recoverable[0].id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(201),
    )
    .await
    .unwrap();
    assert!(matches!(resumed.state, StackOperationState::Completed));

    let branch_a_tip = git(path, &["rev-parse", BRANCH_A]);
    let expected_fork = git(path, &["merge-base", TRUNK_BRANCH, BRANCH_A]);
    assert_eq!(expected_fork, paused_trunk_tip);
    assert_ne!(expected_fork, advanced_trunk_tip);

    let persisted =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap();
    let edge_to_trunk = persisted
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_A && edge.parent_branch == TRUNK_BRANCH)
        .unwrap();
    assert_eq!(edge_to_trunk.fork_oid, expected_fork);
    let node_a = persisted.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    assert_eq!(node_a.tip_oid, branch_a_tip);
}

// see NGG-593: restore_stack_backup left the store untouched, so show/list
// kept reporting the restacked tips and forks after a restore.
#[tokio::test]
async fn restore_stack_backup_persists_the_restored_tips_so_show_matches_live_refs() {
    let (directory, _store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(600).await;
    let path = directory.path();

    let before_restore = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&before_restore, BRANCH_A), git(path, &["rev-parse", BRANCH_A]));
    assert_ne!(node_tip(&before_restore, BRANCH_A), node_tip(&stack, BRANCH_A));
    assert_ne!(node_tip(&before_restore, BRANCH_B), node_tip(&stack, BRANCH_B));

    ngg::stack_commands::restore_stack_backup_impl(
        None,
        store.clone(),
        repo_path.clone(),
        operation.id.as_str().to_string(),
        job(601),
    )
    .await
    .unwrap();

    let live_a = git(path, &["rev-parse", BRANCH_A]);
    let live_b = git(path, &["rev-parse", BRANCH_B]);

    let after_restore = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();

    let node_a = after_restore.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    let node_b = after_restore.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(node_a.tip_oid, live_a);
    assert_eq!(node_b.tip_oid, live_b);
    let original_a = stack.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    let original_b = stack.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(node_a.tip_oid, original_a.tip_oid);
    assert_eq!(node_b.tip_oid, original_b.tip_oid);

    assert_eq!(after_restore.edges.len(), stack.edges.len());
    assert!(!stack.edges.is_empty());
    for edge in &stack.edges {
        assert_eq!(
            edge_fork(&after_restore, &edge.child_branch, &edge.parent_branch),
            edge.fork_oid
        );
    }

    let listed = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path)
        .await
        .unwrap()
        .stacks;
    let listed_stack = listed.iter().find(|listed| listed.id == stack.id).unwrap();
    let listed_a = listed_stack.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    let listed_b = listed_stack.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(listed_a.tip_oid, live_a);
    assert_eq!(listed_b.tip_oid, live_b);
}

// see NGG-593: a restore that does not persist leaves the next restack's
// preview computing "before" tips from the stale, still-restacked store.
#[tokio::test]
async fn restore_stack_backup_leaves_a_correct_baseline_for_the_next_restack_preview() {
    let (directory, _store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(610).await;
    let path = directory.path();

    let before_restore = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&before_restore, BRANCH_B), git(path, &["rev-parse", BRANCH_B]));
    assert_ne!(node_tip(&before_restore, BRANCH_B), node_tip(&stack, BRANCH_B));

    ngg::stack_commands::restore_stack_backup_impl(
        None,
        store.clone(),
        repo_path.clone(),
        operation.id.as_str().to_string(),
        job(611),
    )
    .await
    .unwrap();

    let restored_stack = ngg::stack_commands::get_stack_impl(
        &store,
        repo_path.clone(),
        stack.id.as_str().to_string(),
    )
    .await
    .unwrap();

    let live_a = git(path, &["rev-parse", BRANCH_A]);
    let live_b = git(path, &["rev-parse", BRANCH_B]);

    let preview =
        ngg::stack_commands::preview_stack_restack_impl(repo_path, restored_stack).await.unwrap();

    let before_a = preview.before_edges.iter().find(|edge| edge.child_branch == BRANCH_A).unwrap();
    assert_eq!(before_a.child_oid.as_deref(), Some(live_a.as_str()));

    let before_b = preview.before_edges.iter().find(|edge| edge.child_branch == BRANCH_B).unwrap();
    assert_eq!(before_b.child_oid.as_deref(), Some(live_b.as_str()));
}

// see NGG-593: the persistence added for a completed restack must also
// cover a clean, single-call apply, not only a resumed continue.
#[tokio::test]
async fn apply_stack_restack_persists_tip_and_fork_oids_on_a_clean_completion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_linear_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    advance_trunk(path, "trunk moved\n", "trunk moves ahead of the stack");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(620),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(operation.state, StackOperationState::Completed));

    let live_a = git(path, &["rev-parse", BRANCH_A]);
    let live_b = git(path, &["rev-parse", BRANCH_B]);
    let expected_edge_a_fork = git(path, &["merge-base", TRUNK_BRANCH, BRANCH_A]);
    let expected_edge_b_fork = git(path, &["merge-base", BRANCH_A, BRANCH_B]);

    let persisted =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap();

    let node_a = persisted.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    let node_b = persisted.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(node_a.tip_oid, live_a);
    assert_eq!(node_b.tip_oid, live_b);

    let edge_a = persisted
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_A && edge.parent_branch == TRUNK_BRANCH)
        .unwrap();
    assert_eq!(edge_a.fork_oid, expected_edge_a_fork);

    let edge_b = persisted
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_B && edge.parent_branch == BRANCH_A)
        .unwrap();
    assert_eq!(edge_b.fork_oid, expected_edge_b_fork);
}

// see NGG-593: a skip that completes the operation must persist the nodes
// that did apply, and must leave the skipped node's own record untouched.
#[tokio::test]
async fn skip_stack_restack_node_persists_the_completed_nodes_tip_and_fork_oids() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();

    let original_b = git(path, &["rev-parse", BRANCH_B]);

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly for skip");

    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();

    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;

    let operation = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(630),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    let pauses = match &operation.state {
        StackOperationState::Paused { pauses } => pauses.clone(),
        other => panic!("fixture must pause on the trunk-file conflict, found {other:?}"),
    };
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_B);

    let resumed = ngg::stack_commands::skip_stack_restack_node_impl(
        None,
        store.clone(),
        repo_path.clone(),
        operation.id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(631),
    )
    .await
    .unwrap();
    assert!(matches!(resumed.state, StackOperationState::Completed));

    let live_a = git(path, &["rev-parse", BRANCH_A]);
    let live_b = git(path, &["rev-parse", BRANCH_B]);
    assert_eq!(live_b, original_b, "a skipped node must not move its branch");
    let expected_edge_a_fork = git(path, &["merge-base", TRUNK_BRANCH, BRANCH_A]);

    let persisted =
        ngg::stack_commands::get_stack_impl(&store, repo_path, stack.id.as_str().to_string())
            .await
            .unwrap();

    let node_a = persisted.nodes.iter().find(|node| node.branch_name == BRANCH_A).unwrap();
    let node_b = persisted.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(node_a.tip_oid, live_a);
    assert_eq!(node_b.tip_oid, original_b);

    let edge_a = persisted
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_A && edge.parent_branch == TRUNK_BRANCH)
        .unwrap();
    assert_eq!(edge_a.fork_oid, expected_edge_a_fork);

    let original_edge_b = stack
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_B && edge.parent_branch == BRANCH_A)
        .unwrap();
    let edge_b = persisted
        .edges
        .iter()
        .find(|edge| edge.child_branch == BRANCH_B && edge.parent_branch == BRANCH_A)
        .unwrap();
    assert_eq!(edge_b.fork_oid, original_edge_b.fork_oid);
}

// see NGG-593: restore writes back the forks recorded before the operation;
// recomputing them from merge-base loses the fork of a node skipped earlier.
#[tokio::test]
async fn restore_stack_backup_writes_back_the_pre_operation_forks_after_an_earlier_skip() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let original_b_fork = edge_fork(&stack, BRANCH_B, BRANCH_A);

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly before a skip");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let paused = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(640),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(paused.state, StackOperationState::Paused { .. }), "{:?}", paused.state);
    let skipped = ngg::stack_commands::skip_stack_restack_node_impl(
        None,
        store.clone(),
        repo_path.clone(),
        paused.id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(641),
    )
    .await
    .unwrap();
    assert!(matches!(skipped.state, StackOperationState::Completed));

    let skipped_a_tip = git(path, &["rev-parse", BRANCH_A]);
    let skipped_b_tip = git(path, &["rev-parse", BRANCH_B]);
    let after_skip = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&after_skip, BRANCH_A), skipped_a_tip);
    assert_eq!(node_tip(&after_skip, BRANCH_B), skipped_b_tip);
    assert_eq!(edge_fork(&after_skip, BRANCH_B, BRANCH_A), original_b_fork);

    advance_trunk(path, "line\n", "trunk returns to its original line");
    let second_preview =
        ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), after_skip.clone())
            .await
            .unwrap();
    let restacked = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        after_skip.clone(),
        second_preview,
        job(642),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(restacked.state, StackOperationState::Completed), "{:?}", restacked.state);
    assert_ne!(git(path, &["rev-parse", BRANCH_B]), skipped_b_tip);

    ngg::stack_commands::restore_stack_backup_impl(
        None,
        store.clone(),
        repo_path.clone(),
        restacked.id.as_str().to_string(),
        job(643),
    )
    .await
    .unwrap();
    assert_eq!(git(path, &["rev-parse", BRANCH_A]), skipped_a_tip);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), skipped_b_tip);
    assert_ne!(git(path, &["merge-base", BRANCH_A, BRANCH_B]), original_b_fork);

    let restored = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&restored, BRANCH_A), skipped_a_tip);
    assert_eq!(node_tip(&restored, BRANCH_B), skipped_b_tip);
    assert_eq!(restored.edges.len(), after_skip.edges.len());
    for edge in &after_skip.edges {
        assert_eq!(edge_fork(&restored, &edge.child_branch, &edge.parent_branch), edge.fork_oid);
    }
}

// see NGG-593: abort completes an operation whose refs were all published
// before a crash, and that completion must persist the restacked stack.
#[tokio::test]
async fn abort_that_recovers_a_crash_interrupted_completion_persists_the_restacked_stack() {
    let (directory, store_directory, store, repo_path, stack, operation) =
        completed_linear_restack(650).await;
    let path = directory.path();
    let live_a = git(path, &["rev-parse", BRANCH_A]);
    let live_b = git(path, &["rev-parse", BRANCH_B]);

    let connection =
        Connection::open(store_directory.path().join(store::SQL_DATABASE_FILE_NAME)).unwrap();
    let reopened = connection
        .execute(
            "UPDATE stack_operation SET state = ?1 WHERE id = ?2",
            params![RUNNING_OPERATION_STATE, operation.id.as_str()],
        )
        .unwrap();
    assert_eq!(reopened, 1);
    assert!(!stack.nodes.is_empty());
    for node in &stack.nodes {
        let rewound = connection
            .execute(
                "UPDATE stack_node SET tip_oid = ?1 WHERE stack_id = ?2 AND branch_name = ?3",
                params![node.tip_oid, stack.id.as_str(), node.branch_name],
            )
            .unwrap();
        assert_eq!(rewound, 1);
    }
    assert!(!stack.edges.is_empty());
    for edge in &stack.edges {
        let rewound = connection
            .execute(
                "UPDATE stack_edge SET fork_oid = ?1 WHERE stack_id = ?2 AND child_branch = ?3 AND parent_branch = ?4",
                params![edge.fork_oid, stack.id.as_str(), edge.child_branch, edge.parent_branch],
            )
            .unwrap();
        assert_eq!(rewound, 1);
    }

    let stale = stored_stack(&store, &repo_path, &stack).await;
    assert_ne!(node_tip(&stale, BRANCH_A), live_a);

    let aborted = ngg::stack_commands::abort_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        operation.id.as_str().to_string(),
        job(651),
    )
    .await
    .unwrap();
    assert!(matches!(aborted.state, StackOperationState::Completed), "{:?}", aborted.state);
    assert_eq!(operation_state(&connection, operation.id.as_str()), COMPLETED_OPERATION_STATE);
    assert_eq!(git(path, &["rev-parse", BRANCH_A]), live_a);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), live_b);

    let persisted = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&persisted, BRANCH_A), live_a);
    assert_eq!(node_tip(&persisted, BRANCH_B), live_b);
    assert_eq!(
        edge_fork(&persisted, BRANCH_A, TRUNK_BRANCH),
        git(path, &["merge-base", TRUNK_BRANCH, BRANCH_A])
    );
    assert_eq!(
        edge_fork(&persisted, BRANCH_B, BRANCH_A),
        git(path, &["merge-base", BRANCH_A, BRANCH_B])
    );

    let listed = ngg::stack_commands::list_stacks_for_repository_impl(&store, repo_path)
        .await
        .unwrap()
        .stacks;
    let listed_stack = listed.iter().find(|listed| listed.id == stack.id).unwrap();
    assert_eq!(node_tip(listed_stack, BRANCH_A), live_a);
    assert_eq!(node_tip(listed_stack, BRANCH_B), live_b);
}

// see NGG-593: Completed and the restacked stack commit together, so a failed
// stack write leaves a resumable operation and a retry converges.
#[tokio::test]
async fn a_failed_completion_write_leaves_the_operation_incomplete_and_a_retry_converges() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let stack = build_conflicting_two_node_stack(path);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_string();
    let original_b = git(path, &["rev-parse", BRANCH_B]);

    advance_trunk(path, "trunk moved\n", "trunk moves conflictingly before a blocked skip");
    let preview = ngg::stack_commands::preview_stack_restack_impl(repo_path.clone(), stack.clone())
        .await
        .unwrap();
    let store_directory = tempfile::tempdir().unwrap();
    let store = sql_store_fixture(store_directory.path()).await;
    let paused = ngg::stack_commands::apply_stack_restack_impl(
        None,
        store.clone(),
        repo_path.clone(),
        stack.clone(),
        preview,
        job(660),
        ngg::stack_commands::NODE_BOUNDARY_CANCELLATION,
    )
    .await
    .unwrap();
    assert!(matches!(paused.state, StackOperationState::Paused { .. }), "{:?}", paused.state);

    let connection =
        Connection::open(store_directory.path().join(store::SQL_DATABASE_FILE_NAME)).unwrap();
    connection.execute_batch(BLOCK_STACK_EDGE_WRITES).unwrap();
    ngg::stack_commands::skip_stack_restack_node_impl(
        None,
        store.clone(),
        repo_path.clone(),
        paused.id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(661),
    )
    .await
    .unwrap_err();
    assert_ne!(operation_state(&connection, paused.id.as_str()), COMPLETED_OPERATION_STATE);
    let recoverable =
        ngg::stack_commands::list_recoverable_stack_operations_impl(&store, repo_path.clone())
            .await
            .unwrap();
    assert_eq!(recoverable.len(), 1);
    assert_eq!(recoverable[0].id, paused.id);
    let unchanged = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&unchanged, BRANCH_A), node_tip(&stack, BRANCH_A));

    connection.execute_batch(UNBLOCK_STACK_EDGE_WRITES).unwrap();
    let resumed = ngg::stack_commands::skip_stack_restack_node_impl(
        None,
        store.clone(),
        repo_path.clone(),
        paused.id.as_str().to_string(),
        BRANCH_B.to_string(),
        job(662),
    )
    .await
    .unwrap();
    assert!(matches!(resumed.state, StackOperationState::Completed), "{:?}", resumed.state);
    assert_eq!(operation_state(&connection, paused.id.as_str()), COMPLETED_OPERATION_STATE);

    let live_a = git(path, &["rev-parse", BRANCH_A]);
    assert_eq!(git(path, &["rev-parse", BRANCH_B]), original_b);
    let persisted = stored_stack(&store, &repo_path, &stack).await;
    assert_eq!(node_tip(&persisted, BRANCH_A), live_a);
    assert_eq!(node_tip(&persisted, BRANCH_B), original_b);
    assert_eq!(
        edge_fork(&persisted, BRANCH_A, TRUNK_BRANCH),
        git(path, &["merge-base", TRUNK_BRANCH, BRANCH_A])
    );
    assert_eq!(edge_fork(&persisted, BRANCH_B, BRANCH_A), edge_fork(&stack, BRANCH_B, BRANCH_A));
}

#[tokio::test]
async fn reconcile_stack_exposes_deleted_nodes_and_parents_as_orphaned() {
    for branch in [BRANCH_A, BRANCH_B] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let stack = build_linear_two_node_stack(path);
        enroll(path);
        git(path, &["branch", "-D", branch]);
        let outcomes =
            ngg::stack_commands::reconcile_stack_impl(path.to_str().unwrap().to_string(), stack)
                .await
                .unwrap();
        assert_eq!(outcomes.len(), 2);
        let a = outcomes.iter().find(|entry| entry.branch_name == BRANCH_A).unwrap();
        let b = outcomes.iter().find(|entry| entry.branch_name == BRANCH_B).unwrap();
        assert_eq!(b.outcome, StackNodeOutcome::Orphaned);
        assert_eq!(
            a.outcome,
            if branch == BRANCH_A { StackNodeOutcome::Orphaned } else { StackNodeOutcome::InSync }
        );
    }
}
