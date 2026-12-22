#[path = "../support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::path::Path;

use shared_types::stack::STACK_SCHEMA_VERSION;
use shared_types::{PrQuery, PrQueryState};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, LocalDirectoryPath, OutboxState,
    ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord, PullRequestState,
    RECORD_ID_LENGTH, RecordId, RepoRelativePath, RepositoryRecord, ReviewDraftRecord,
    ReviewDraftVerdict, SHORT_OID_LENGTH, SavedPrViewRecord, SqlStore, StackEdgeRecord,
    StackImportRecord, StackNativeChainOverrideRecord, StackNodeRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackProvenanceRecord, StackRecord,
    StoredDeployment, StoredForeignStackTool, StoredProviderKind, StoredStackOperationKind,
    StoredStackResolutionTier, StoredStackStepAction, StoredStackStepState, WorktreePresence,
    WorktreeRecord,
};
use tempfile::TempDir;

pub fn put_repository_settings(
    store: &SqlStore,
    identity: &str,
    settings: shared_types::RepositorySettings,
) -> shared_errors::Result<shared_types::RepositorySettings> {
    store::update_repository_settings(store, identity, |_| Ok(settings))
}

pub const REPOSITORY_ID_SEED: &str = "a1";
pub const WORKTREE_ID_SEED: &str = "b2";
pub const PROVIDER_ACCOUNT_ID_SEED: &str = "c3";
pub const PROVIDER_REPOSITORY_ID_SEED: &str = "d4";
pub const PULL_REQUEST_ID_SEED: &str = "e5";
pub const REVIEW_DRAFT_ID_SEED: &str = "f6";
pub const DRAFT_COMMENT_ID_SEED: &str = "07";
pub const SAVED_VIEW_ID_SEED: &str = "18";
pub const PROVIDER_ACCOUNT_LOGIN: &str = "octocat";
pub const BASE_TIMESTAMP: i64 = 1_700_000_000;
pub fn scratch() -> TempDir {
    TempDir::new().expect("temporary directory")
}

const STACK_ENGINE_FILE: &str = "stack-engine.redb";

pub fn open_stack_engine(directory: &Path) -> Engine {
    Engine::open(&directory.join(STACK_ENGINE_FILE), DEFAULT_COMMIT_LIMITS).expect("stack engine")
}

pub fn seeded_id(seed: &str) -> RecordId {
    let repeated = seed.repeat(RECORD_ID_LENGTH / seed.len());
    RecordId::parse(&repeated).expect("seeded record id")
}

pub fn seeded_oid(seed: &str) -> CommitOid {
    let repeated = seed.repeat(SHORT_OID_LENGTH / seed.len());
    CommitOid::parse(&repeated).expect("seeded commit oid")
}

pub fn repository() -> RepositoryRecord {
    RepositoryRecord {
        id: seeded_id(REPOSITORY_ID_SEED),
        canonical_git_dir: LocalDirectoryPath::parse("/workspace/ngg/.git")
            .expect("canonical git dir"),
        display_name: "ngg".to_string(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: Some(1),
    }
}

pub fn worktree() -> WorktreeRecord {
    WorktreeRecord {
        id: seeded_id(WORKTREE_ID_SEED),
        repository_id: seeded_id(REPOSITORY_ID_SEED),
        last_known_path: LocalDirectoryPath::parse("/workspace/ngg").expect("worktree path"),
        last_seen_at: BASE_TIMESTAMP,
        presence: WorktreePresence::Present,
    }
}

pub fn provider_account() -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "4711".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/ngg")
            .expect("credential reference"),
        login: Some(PROVIDER_ACCOUNT_LOGIN.to_string()),
    }
}

pub fn provider_repository() -> ProviderRepositoryRecord {
    ProviderRepositoryRecord {
        id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        remote_repository_id: "99001".to_string(),
        display_name: "exploshot/ngg".to_string(),
        full_path: "exploshot/ngg".to_string(),
    }
}

pub fn pull_request(head: &CommitOid) -> PullRequestRecord {
    PullRequestRecord {
        id: seeded_id(PULL_REQUEST_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
        remote_pull_request_id: "pr-22".to_string(),
        number: 22,
        title: "embedded sql slice".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        fetched_at: BASE_TIMESTAMP,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    }
}

pub fn review_draft(head: &CommitOid, state: OutboxState) -> ReviewDraftRecord {
    ReviewDraftRecord {
        id: seeded_id(REVIEW_DRAFT_ID_SEED),
        pull_request_id: seeded_id(PULL_REQUEST_ID_SEED),
        local_repository_id: seeded_id(REPOSITORY_ID_SEED),
        worktree_id: Some(seeded_id(WORKTREE_ID_SEED)),
        base_oid: seeded_oid("10"),
        head_oid: head.clone(),
        state,
        verdict: ReviewDraftVerdict::Pending,
        body: "first pass".to_string(),
        updated_at: BASE_TIMESTAMP,
    }
}

pub fn draft_comment(id_seed: &str, anchor: &CommitOid) -> DraftCommentRecord {
    DraftCommentRecord {
        id: seeded_id(id_seed),
        review_draft_id: seeded_id(REVIEW_DRAFT_ID_SEED),
        path: RepoRelativePath::parse("crates/store/src/sql/store.rs").expect("comment path"),
        side: DiffSide::Modified,
        line_start: 12,
        line_end: 18,
        context_hash: "9f1c".to_string(),
        body: "this needs a bound".to_string(),
        anchor_head_oid: anchor.clone(),
        updated_at: BASE_TIMESTAMP,
    }
}

pub fn saved_pr_view(scope: Option<&RecordId>) -> SavedPrViewRecord {
    SavedPrViewRecord {
        id: seeded_id(SAVED_VIEW_ID_SEED),
        provider_account_id: scope.cloned(),
        name: "open pull requests".to_string(),
        filter: PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::TitleContains("sql".to_string()),
        ]),
        sort_order: 0,
        updated_at: BASE_TIMESTAMP,
    }
}

pub fn open_store(directory: &Path) -> SqlStore {
    store::open_app_sql_store(directory).expect("sql store opened")
}

const ISSUE_CACHE_FILE: &str = "issue-cache.redb";

pub fn open_store_with_issue_cache(directory: &Path) -> SqlStore {
    open_store_with_cache_handle(directory).0
}

pub fn open_store_with_cache_handle(
    directory: &Path,
) -> (SqlStore, std::sync::Arc<store::StoreHandle>) {
    let store = open_store(directory);
    let cache = std::sync::Arc::new(
        store::open_or_create(&directory.join(ISSUE_CACHE_FILE)).expect("issue cache"),
    );
    store.attach_issue_cache(std::sync::Arc::clone(&cache)).expect("issue cache attached");
    (store, cache)
}

pub async fn seed_chain(store: &SqlStore, head: &CommitOid) {
    store.seed_repository(repository()).await.expect("repository written");
    store.upsert_worktree(worktree()).await.expect("worktree written");
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store
        .seed_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
    store.upsert_pull_request(pull_request(head)).await.expect("pull request written");
}

pub const STACK_OPERATION_ID_SEED: &str = "29";
pub const STACK_REPOSITORY_IDENTITY: &str = "/workspace/ngg";
pub const STACK_OTHER_REPOSITORY_IDENTITY: &str = "/workspace/other";

pub fn stack_operation_id() -> RecordId {
    seeded_id(STACK_OPERATION_ID_SEED)
}

pub fn stack_node(branch_name: &str, oid_seed: &str) -> StackNodeRecord {
    StackNodeRecord {
        branch_name: branch_name.to_string(),
        tip_oid: seeded_oid(oid_seed),
        provider_binding: None,
    }
}

pub fn stack_edge(child_branch: &str, parent_branch: &str, primary: bool) -> StackEdgeRecord {
    StackEdgeRecord {
        child_branch: child_branch.to_string(),
        parent_branch: parent_branch.to_string(),
        fork_oid: seeded_oid("30"),
        primary,
    }
}

pub fn stack_native_chain_override(
    fork_branch: &str,
    native_child_branch: &str,
) -> StackNativeChainOverrideRecord {
    StackNativeChainOverrideRecord {
        fork_branch: fork_branch.to_string(),
        native_child_branch: native_child_branch.to_string(),
    }
}

pub fn stack(
    id: &str,
    repository_identity: &str,
    nodes: Vec<StackNodeRecord>,
    edges: Vec<StackEdgeRecord>,
) -> StackRecord {
    StackRecord {
        id: id.to_string(),
        repository_identity: repository_identity.to_string(),
        trunk_branch: "main".to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION as i32,
        provenance: StackProvenanceRecord::Native,
        nodes,
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    }
}

// see NGG-593: a restack journalled before migration 38 has no restore-edge
// table to snapshot into, so its stack must carry no edges.
pub fn stack_import_record() -> StackImportRecord {
    StackImportRecord {
        tool: StoredForeignStackTool::GhStack,
        location: ".git/gh-stack".to_string(),
        detected_format: "gh-stack-v1".to_string(),
        detected_version: "1.2.0".to_string(),
        digest: "deadbeefcafe".to_string(),
        imported_at_unix_ms: BASE_TIMESTAMP,
    }
}

pub fn stack_step(
    ordinal: i32,
    branch_name: &str,
    state: StoredStackStepState,
) -> StackOperationStepRecord {
    StackOperationStepRecord {
        ordinal,
        branch_name: branch_name.to_string(),
        action: StoredStackStepAction::RefUpdate {
            ref_name: format!("refs/heads/{branch_name}"),
            expected_oid: seeded_oid("31").as_str().to_string(),
            new_oid: seeded_oid("32").as_str().to_string(),
            backup_ref: format!("refs/stack-backup/{branch_name}"),
        },
        state,
        resolution: None,
        resolution_detail: None,
    }
}

pub fn stack_step_resolved(
    ordinal: i32,
    branch_name: &str,
    state: StoredStackStepState,
    resolution: StoredStackResolutionTier,
) -> StackOperationStepRecord {
    StackOperationStepRecord {
        resolution: Some(resolution),
        ..stack_step(ordinal, branch_name, state)
    }
}

pub fn stack_operation(
    stack_id: &str,
    repository_identity: &str,
    state: StackOperationStateRecord,
    steps: Vec<StackOperationStepRecord>,
) -> StackOperationRecord {
    StackOperationRecord {
        id: stack_operation_id(),
        stack_id: stack_id.to_string(),
        repository_identity: repository_identity.to_string(),
        kind: StoredStackOperationKind::Restack,
        state,
        steps,
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    }
}
