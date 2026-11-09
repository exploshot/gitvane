use std::path::Path;

use diesel::SqliteConnection;
use diesel::prelude::*;
use shared_types::stack::STACK_SCHEMA_VERSION;
use shared_types::{PrQuery, PrQueryState};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, LocalDirectoryPath,
    ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord, PullRequestState,
    RECORD_ID_LENGTH, RecordId, RepoRelativePath, RepositoryRecord, ReviewDraftRecord,
    ReviewDraftState, ReviewDraftVerdict, SHORT_OID_LENGTH, SavedPrViewRecord, SqlStore,
    StackEdgeRecord, StackImportRecord, StackNativeChainOverrideRecord, StackNodeRecord,
    StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    StackProvenanceRecord, StackRecord, StoredDeployment, StoredForeignStackTool,
    StoredProviderKind, StoredStackOperationKind, StoredStackResolutionTier, StoredStackStepAction,
    StoredStackStepState, WorktreePresence, WorktreeRecord, open_migrated, sql_database_path,
};
use tempfile::TempDir;

pub const REPOSITORY_ID_SEED: &str = "a1";
pub const EMBEDDED_MIGRATION_COUNT: usize = 141;
pub const RESERVED_MIGRATION_VERSIONS: [usize; 1] = [90];
pub const LATEST_MIGRATION_VERSION: usize = 142;

pub fn latest_migration_version() -> String {
    format!("{LATEST_MIGRATION_VERSION:014}")
}

pub fn expected_migration_versions() -> Vec<String> {
    (1..=LATEST_MIGRATION_VERSION)
        .filter(|version| !RESERVED_MIGRATION_VERSIONS.contains(version))
        .map(|version| format!("{version:014}"))
        .collect()
}
pub const WORKTREE_ID_SEED: &str = "b2";
pub const PROVIDER_ACCOUNT_ID_SEED: &str = "c3";
pub const PROVIDER_REPOSITORY_ID_SEED: &str = "d4";
pub const PULL_REQUEST_ID_SEED: &str = "e5";
pub const REVIEW_DRAFT_ID_SEED: &str = "f6";
pub const DRAFT_COMMENT_ID_SEED: &str = "07";
pub const SAVED_VIEW_ID_SEED: &str = "18";
pub const PROVIDER_ACCOUNT_LOGIN: &str = "octocat";
pub const BASE_TIMESTAMP: i64 = 1_700_000_000;
pub const STACK_BINDING_SOURCE_REPOSITORY_VERSION: &str = "00000000000036";
pub const STACK_STEP_STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";

pub fn scratch() -> TempDir {
    TempDir::new().expect("temporary directory")
}

pub fn migration_number(version: &str) -> usize {
    version.parse().expect("numeric migration version")
}

const STACK_ENGINE_FILE: &str = "stack-engine.redb";

pub fn open_stack_engine(directory: &Path) -> Engine {
    Engine::open(&directory.join(STACK_ENGINE_FILE), DEFAULT_COMMIT_LIMITS).expect("stack engine")
}

pub fn open_in(directory: &Path) -> SqliteConnection {
    open_migrated(&sql_database_path(directory)).expect("migrated database")
}

pub fn open_with_stack_step_structural_resolution(directory: &Path) -> SqliteConnection {
    let mut connection = open_in(directory);
    revert_after(&mut connection, STACK_STEP_STRUCTURAL_RESOLUTION_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert!(!applied.is_empty());
    assert_eq!(applied.last().map(String::as_str), Some(STACK_STEP_STRUCTURAL_RESOLUTION_VERSION));
    connection
}

pub fn open_before_stack_binding_source_repository(directory: &Path) -> SqliteConnection {
    let mut connection = open_with_stack_step_structural_resolution(directory);
    let applied = applied_migration_versions(&mut connection);
    assert!(!applied.iter().any(|version| version == STACK_BINDING_SOURCE_REPOSITORY_VERSION));
    connection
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

pub fn review_draft(head: &CommitOid, state: ReviewDraftState) -> ReviewDraftRecord {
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

pub async fn seed_chain(store: &SqlStore, head: &CommitOid) {
    store.upsert_repository(repository()).await.expect("repository written");
    store.upsert_worktree(worktree()).await.expect("worktree written");
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
    store.upsert_pull_request(pull_request(head)).await.expect("pull request written");
}

pub const TABLE_OBJECT_TYPE: &str = "table";
pub const CREATE_TABLE_PREFIX: &str = "CREATE TABLE ";
pub const TABLE_NAME_TERMINATORS: [char; 2] = ['(', ';'];

pub fn created_table_names(migration_sql: &str) -> Vec<String> {
    migration_sql
        .match_indices(CREATE_TABLE_PREFIX)
        .filter_map(|(offset, _)| {
            migration_sql[offset + CREATE_TABLE_PREFIX.len()..]
                .split_whitespace()
                .next()
                .map(|token| token.trim_matches(&TABLE_NAME_TERMINATORS[..]).to_string())
        })
        .filter(|name| !name.is_empty())
        .collect()
}

pub fn applied_migration_versions(connection: &mut SqliteConnection) -> Vec<String> {
    use diesel_migrations::MigrationHarness;

    let mut versions: Vec<String> = connection
        .applied_migrations()
        .expect("applied migrations")
        .iter()
        .map(|version| version.to_string())
        .collect();
    versions.sort_by_key(|version| version.parse::<u64>().expect("numeric migration version"));
    versions
}

pub fn revert_after(connection: &mut SqliteConnection, version: &str) {
    use diesel_migrations::MigrationHarness;

    let applied = applied_migration_versions(connection);
    assert!(
        applied.iter().any(|candidate| candidate == version),
        "migration {version} is not applied, so reverting after it proves nothing"
    );

    for _ in 0..applied.len() {
        let latest = applied_migration_versions(connection)
            .into_iter()
            .max()
            .expect("at least one applied migration");
        if latest == version {
            return;
        }
        connection.revert_last_migration(store::MIGRATIONS).expect("harness revert migration");
    }
    panic!("migration {version} never became the latest applied migration");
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

pub mod catalog {
    diesel::table! {
        sqlite_master (name) {
            #[sql_name = "type"]
            object_type -> Text,
            name -> Text,
        }
    }
}

pub const TABLE_OBJECT_TYPE: &str = "table";

pub fn user_table_names(connection: &mut SqliteConnection) -> Vec<String> {
    use diesel::prelude::*;

    catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(TABLE_OBJECT_TYPE))
        .filter(catalog::sqlite_master::name.not_like(store::SQLITE_INTERNAL_TABLE_PATTERN))
        .filter(catalog::sqlite_master::name.ne(store::DIESEL_MIGRATION_TABLE))
        .order(catalog::sqlite_master::name.asc())
        .select(catalog::sqlite_master::name)
        .load::<String>(connection)
        .expect("catalog listing")
}
