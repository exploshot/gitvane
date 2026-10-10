use std::path::Path;

use diesel::SqliteConnection;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::Text;
use shared_types::stack::STACK_SCHEMA_VERSION;
use shared_types::{PrQuery, PrQueryState};
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, LocalDirectoryPath,
    ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord, PullRequestState,
    RECORD_ID_LENGTH, RecordId, RepoRelativePath, RepositoryRecord, ReviewDraftRecord,
    ReviewDraftState, ReviewDraftVerdict, SHORT_OID_LENGTH, SavedPrViewRecord, StackEdgeRecord,
    StackImportRecord, StackNativeChainOverrideRecord, StackNodeRecord, StackOperationRecord,
    StackOperationStateRecord, StackOperationStepRecord, StackProvenanceRecord, StackRecord,
    StoredDeployment, StoredForeignStackTool, StoredProviderKind, StoredStackOperationKind,
    StoredStackResolutionTier, StoredStackStepAction, StoredStackStepState, WorktreePresence,
    WorktreeRecord, open_migrated, sql_database_path,
};
use tempfile::TempDir;

pub const REPOSITORY_ID_SEED: &str = "a1";
pub const EMBEDDED_MIGRATION_COUNT: usize = 111;
const CONTIGUOUS_MIGRATION_COUNT: usize = 89;
const PROCESS_IDENTITY_MIGRATION_VERSION: &str = "00000000000091";
const RETENTION_SWEEP_STATUS_MIGRATION_VERSION: &str = "00000000000092";
const BUS_MAILBOX_REVISION_MIGRATION_VERSION: &str = "00000000000093";
const PREVIEW_MIGRATION_VERSION: &str = "00000000000095";
const PREVIEW_SCOPE_RECOVERY_MIGRATION_VERSION: &str = "00000000000096";
const PREVIEW_SNAPSHOT_MIGRATION_VERSION: &str = "00000000000097";
const PREVIEW_VM_OWNERSHIP_MIGRATION_VERSION: &str = "00000000000098";
const PREVIEW_RUNNING_MIGRATION_VERSION: &str = "00000000000099";
const EGRESS_LEDGER_MIGRATION_VERSION: &str = "00000000000103";
const PREVIEW_MAPPING_MIGRATION_VERSION: &str = "00000000000111";
const REVIEW_DRAFT_SUBMISSION_STARTED_MIGRATION_VERSION: &str = "00000000000094";
const PROVIDER_REPOSITORY_SUPERSEDED_MIGRATION_VERSION: &str = "00000000000102";
const PREVIEW_PROCESS_OWNERSHIP_MIGRATION_VERSION: &str = "00000000000105";
const PREVIEW_STOP_REQUEST_MIGRATION_VERSION: &str = "00000000000106";
const PREVIEW_GUEST_LIVENESS_MIGRATION_VERSION: &str = "00000000000107";
const PREVIEW_ENDPOINT_MIGRATION_VERSION: &str = "00000000000108";
const FLOWS_MIGRATION_VERSION: &str = "00000000000109";
const FLOW_EXECUTIONS_MIGRATION_VERSION: &str = "00000000000110";
const PREVIEW_REPOSITORY_PATH_MIGRATION_VERSION: &str = "00000000000112";
const PULL_REQUEST_DISPLAY_MIGRATION_VERSION: &str = "00000000000100";
const AGENT_RUN_ORIGIN_MIGRATION_VERSION: &str = "00000000000101";
const PULL_REQUEST_FLOW_MIGRATION_VERSION: &str = "00000000000104";

pub fn expected_migration_versions() -> Vec<String> {
    let mut versions: Vec<String> =
        (1..=CONTIGUOUS_MIGRATION_COUNT).map(|version| format!("{version:014}")).collect();
    versions.push(PROCESS_IDENTITY_MIGRATION_VERSION.to_owned());
    versions.push(RETENTION_SWEEP_STATUS_MIGRATION_VERSION.to_owned());
    versions.push(BUS_MAILBOX_REVISION_MIGRATION_VERSION.to_owned());
    versions.push(REVIEW_DRAFT_SUBMISSION_STARTED_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_SCOPE_RECOVERY_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_SNAPSHOT_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_VM_OWNERSHIP_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_RUNNING_MIGRATION_VERSION.to_owned());
    versions.push(PULL_REQUEST_DISPLAY_MIGRATION_VERSION.to_owned());
    versions.push(AGENT_RUN_ORIGIN_MIGRATION_VERSION.to_owned());
    versions.push(PROVIDER_REPOSITORY_SUPERSEDED_MIGRATION_VERSION.to_owned());
    versions.push(EGRESS_LEDGER_MIGRATION_VERSION.to_owned());
    versions.push(PULL_REQUEST_FLOW_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_PROCESS_OWNERSHIP_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_STOP_REQUEST_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_GUEST_LIVENESS_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_ENDPOINT_MIGRATION_VERSION.to_owned());
    versions.push(FLOWS_MIGRATION_VERSION.to_owned());
    versions.push(FLOW_EXECUTIONS_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_MAPPING_MIGRATION_VERSION.to_owned());
    versions.push(PREVIEW_REPOSITORY_PATH_MIGRATION_VERSION.to_owned());
    versions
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

const HISTORICAL_MIGRATIONS: [(&str, &str); 22] = [
    ("00000000000001", include_str!("../../migrations/00000000000001_initial/up.sql")),
    (
        "00000000000002",
        include_str!("../../migrations/00000000000002_pull_request_sync_state/up.sql"),
    ),
    (
        "00000000000003",
        include_str!("../../migrations/00000000000003_pull_request_rich_projection/up.sql"),
    ),
    (
        "00000000000004",
        include_str!("../../migrations/00000000000004_saved_pr_view_filter_indexes/up.sql"),
    ),
    ("00000000000005", include_str!("../../migrations/00000000000005_saved_pr_view_scope/up.sql")),
    (
        "00000000000006",
        include_str!("../../migrations/00000000000006_pull_request_sync_failure_page_cap/up.sql"),
    ),
    (
        "00000000000007",
        include_str!("../../migrations/00000000000007_review_draft_discarded_state/up.sql"),
    ),
    (
        "00000000000008",
        include_str!("../../migrations/00000000000008_saved_pr_view_preset_seed/up.sql"),
    ),
    (
        "00000000000009",
        include_str!("../../migrations/00000000000009_review_draft_unconfirmed_state/up.sql"),
    ),
    (
        "00000000000010",
        include_str!("../../migrations/00000000000010_repository_provider_link/up.sql"),
    ),
    (
        "00000000000011",
        include_str!("../../migrations/00000000000011_provider_account_git_host/up.sql"),
    ),
    (
        "00000000000012",
        include_str!("../../migrations/00000000000012_provider_repository_full_path/up.sql"),
    ),
    (
        "00000000000013",
        include_str!("../../migrations/00000000000013_provider_account_host_normalization/up.sql"),
    ),
    (
        "00000000000014",
        include_str!("../../migrations/00000000000014_pull_request_reviewer/up.sql"),
    ),
    (
        "00000000000015",
        include_str!("../../migrations/00000000000015_provider_account_login/up.sql"),
    ),
    (
        "00000000000016",
        include_str!("../../migrations/00000000000016_login_case_normalization/up.sql"),
    ),
    ("00000000000017", include_str!("../../migrations/00000000000017_pull_request_inbox/up.sql")),
    (
        "00000000000018",
        include_str!("../../migrations/00000000000018_provider_account_team/up.sql"),
    ),
    ("00000000000019", include_str!("../../migrations/00000000000019_stack_persistence/up.sql")),
    (
        "00000000000020",
        include_str!("../../migrations/00000000000020_stack_step_resolution/up.sql"),
    ),
    (
        "00000000000021",
        include_str!("../../migrations/00000000000021_stack_operation_merge_base_collapse/up.sql"),
    ),
    (
        "00000000000022",
        include_str!("../../migrations/00000000000022_pull_request_sync_failure_cause/up.sql"),
    ),
];

const MIGRATION_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)";
const INSERT_MIGRATION_SQL: &str =
    "INSERT OR IGNORE INTO __diesel_schema_migrations (version) VALUES (?1)";
const DURABLE_STATE_VERSION: &str = "00000000000023";
const DURABLE_STATE_UP_SQL: &str =
    include_str!("../../migrations/00000000000023_durable_state/up.sql");

pub fn open_before_durable(directory: &Path) -> SqliteConnection {
    let path = sql_database_path(directory);
    let rendered = path.to_str().expect("historical database path");
    let mut connection = SqliteConnection::establish(rendered).expect("historical database");
    connection.batch_execute("PRAGMA foreign_keys = ON;").expect("historical foreign keys");
    connection.batch_execute(MIGRATION_TABLE_SQL).expect("historical migration table");
    apply_remaining_historical_migrations(&mut connection);
    connection
}

pub fn open_before_stack_submission_actions(directory: &Path) -> SqliteConnection {
    let mut connection = open_before_durable(directory);
    connection
        .transaction::<_, diesel::result::Error, _>(|connection| {
            let inserted = diesel::sql_query(INSERT_MIGRATION_SQL)
                .bind::<Text, _>(DURABLE_STATE_VERSION)
                .execute(connection)?;
            if inserted == 1 {
                connection.batch_execute(DURABLE_STATE_UP_SQL)?;
            }
            Ok(())
        })
        .expect("durable migration before submission actions");
    connection
}

pub fn open_before_review_analysis(directory: &Path) -> SqliteConnection {
    let mut connection = open_before_stack_submission_actions(directory);
    let applied = apply_next_migration(&mut connection);
    assert_eq!(applied, "00000000000024");
    connection
}

pub fn apply_remaining_historical_migrations(connection: &mut SqliteConnection) {
    for (version, up_sql) in HISTORICAL_MIGRATIONS {
        connection
            .transaction::<_, diesel::result::Error, _>(|connection| {
                let inserted = diesel::sql_query(INSERT_MIGRATION_SQL)
                    .bind::<Text, _>(version)
                    .execute(connection)?;
                if inserted == 1 {
                    connection.batch_execute(up_sql)?;
                }
                Ok(())
            })
            .expect("historical migration");
    }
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

pub fn seed_chain(connection: &mut SqliteConnection, head: &CommitOid) {
    #[derive(diesel::QueryableByName)]
    struct ColumnCount {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }

    let columns: ColumnCount = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM pragma_table_info('pull_request') WHERE name = 'assignees_json'",
    )
    .get_result(connection)
    .expect("pull request schema inspected");
    if columns.count == 0 {
        seed_chain_before_review_publication(connection, head);
        return;
    }
    store::upsert_repository(connection, &repository()).expect("repository written");
    store::upsert_worktree(connection, &worktree()).expect("worktree written");
    let origin_columns: ColumnCount = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM pragma_table_info('provider_account') WHERE name = 'origin'",
    )
    .get_result(connection)
    .expect("provider account schema inspected");
    if origin_columns.count == 0 {
        insert_provider_account_before_origin(connection, &provider_account())
            .expect("historical account written");
    } else {
        store::upsert_provider_account(connection, &provider_account()).expect("account written");
    }
    store::upsert_provider_repository(connection, &provider_repository())
        .expect("provider repository written");
    store::upsert_pull_request(connection, &pull_request(head)).expect("pull request written");
}

pub fn seed_chain_before_review_publication(connection: &mut SqliteConnection, head: &CommitOid) {
    let repository = repository();
    let worktree = worktree();
    let account = provider_account();
    let provider_repository = provider_repository();
    let pull_request = pull_request(head);
    let statements = format!(
        "INSERT INTO repository (id, canonical_git_dir, display_name, last_opened_at, pinned_rank) \
         VALUES ('{}', '{}', '{}', {}, 1); \
         INSERT INTO worktree (id, repository_id, last_known_path, last_seen_at, presence) \
         VALUES ('{}', '{}', '{}', {}, 'present'); \
         INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference, login) \
         VALUES ('{}', 'github', 'cloud', '{}', '{}', '{}', '{}'); \
         INSERT INTO provider_repository \
         (id, provider_account_id, remote_repository_id, display_name, full_path) \
         VALUES ('{}', '{}', '{}', '{}', '{}'); \
         INSERT INTO pull_request \
         (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, \
          fetched_at, base_oid, author, labels_json, review_decision, provider_updated_at) \
         VALUES ('{}', '{}', '{}', {}, '{}', 'open', '{}', {}, NULL, NULL, NULL, NULL, NULL);",
        repository.id.as_str(),
        repository.canonical_git_dir.as_str(),
        repository.display_name,
        repository.last_opened_at,
        worktree.id.as_str(),
        worktree.repository_id.as_str(),
        worktree.last_known_path.as_str(),
        worktree.last_seen_at,
        account.id.as_str(),
        account.host.as_str(),
        account.remote_account_id,
        account.credential_reference.as_str(),
        PROVIDER_ACCOUNT_LOGIN,
        provider_repository.id.as_str(),
        provider_repository.provider_account_id.as_str(),
        provider_repository.remote_repository_id,
        provider_repository.display_name,
        provider_repository.full_path,
        pull_request.id.as_str(),
        pull_request.provider_repository_id.as_str(),
        pull_request.remote_pull_request_id,
        pull_request.number,
        pull_request.title,
        pull_request.head_oid.as_str(),
        pull_request.fetched_at,
    );
    connection.batch_execute(&statements).expect("historical seed chain written");
}

pub const PROVIDER_REPOSITORY_INSERT_BEFORE_FULL_PATH: &str = "INSERT INTO provider_repository (id, provider_account_id, remote_repository_id, display_name) \
     VALUES ($1, $2, $3, $4)";

// see NGG-339: seeds provider_account against the pre-migration-15 column list
pub const PROVIDER_ACCOUNT_INSERT_BEFORE_LOGIN: &str = "INSERT INTO provider_account \
     (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
     VALUES ($1, $2, $3, $4, $5, $6)";

pub fn insert_provider_account_before_login(
    connection: &mut SqliteConnection,
    record: &ProviderAccountRecord,
) -> diesel::QueryResult<usize> {
    use diesel::prelude::*;

    diesel::sql_query(PROVIDER_ACCOUNT_INSERT_BEFORE_LOGIN)
        .bind::<diesel::sql_types::Text, _>(record.id.as_str())
        .bind::<diesel::sql_types::Text, _>(record.provider_kind.as_str())
        .bind::<diesel::sql_types::Text, _>(record.deployment.as_str())
        .bind::<diesel::sql_types::Text, _>(record.host.as_str())
        .bind::<diesel::sql_types::Text, _>(record.remote_account_id.as_str())
        .bind::<diesel::sql_types::Text, _>(record.credential_reference.as_str())
        .execute(connection)
}

pub fn insert_provider_account_before_origin(
    connection: &mut SqliteConnection,
    record: &ProviderAccountRecord,
) -> diesel::QueryResult<usize> {
    diesel::sql_query(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference, login) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind::<diesel::sql_types::Text, _>(record.id.as_str())
    .bind::<diesel::sql_types::Text, _>(record.provider_kind.as_str())
    .bind::<diesel::sql_types::Text, _>(record.deployment.as_str())
    .bind::<diesel::sql_types::Text, _>(record.host.as_str())
    .bind::<diesel::sql_types::Text, _>(record.remote_account_id.as_str())
    .bind::<diesel::sql_types::Text, _>(record.credential_reference.as_str())
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(record.login.as_deref())
    .execute(connection)
}

pub fn upsert_provider_account_for_schema(
    connection: &mut SqliteConnection,
    record: &ProviderAccountRecord,
) -> std::result::Result<(), String> {
    #[derive(diesel::QueryableByName)]
    struct ColumnCount {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }

    let columns: ColumnCount = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM pragma_table_info('provider_account') WHERE name = 'origin'",
    )
    .get_result(connection)
    .map_err(|error| error.to_string())?;
    if columns.count != 0 {
        return store::upsert_provider_account(connection, record)
            .map_err(|error| error.to_string());
    }
    diesel::sql_query(
        "INSERT INTO provider_account \
         (id, provider_kind, deployment, host, remote_account_id, credential_reference, login) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT(id) DO UPDATE SET \
         provider_kind = excluded.provider_kind, deployment = excluded.deployment, \
         host = excluded.host, remote_account_id = excluded.remote_account_id, \
         credential_reference = excluded.credential_reference, login = excluded.login",
    )
    .bind::<diesel::sql_types::Text, _>(record.id.as_str())
    .bind::<diesel::sql_types::Text, _>(record.provider_kind.as_str())
    .bind::<diesel::sql_types::Text, _>(record.deployment.as_str())
    .bind::<diesel::sql_types::Text, _>(record.host.as_str())
    .bind::<diesel::sql_types::Text, _>(record.remote_account_id.as_str())
    .bind::<diesel::sql_types::Text, _>(record.credential_reference.as_str())
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(record.login.as_deref())
    .execute(connection)
    .map_err(|error| error.to_string())?;
    Ok(())
}

pub fn insert_provider_repository_before_full_path(
    connection: &mut SqliteConnection,
    record: &ProviderRepositoryRecord,
) -> diesel::QueryResult<usize> {
    use diesel::prelude::*;

    diesel::sql_query(PROVIDER_REPOSITORY_INSERT_BEFORE_FULL_PATH)
        .bind::<diesel::sql_types::Text, _>(record.id.as_str())
        .bind::<diesel::sql_types::Text, _>(record.provider_account_id.as_str())
        .bind::<diesel::sql_types::Text, _>(record.remote_repository_id.as_str())
        .bind::<diesel::sql_types::Text, _>(record.display_name.as_str())
        .execute(connection)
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

pub fn revert_through(connection: &mut SqliteConnection, version: &str) {
    use diesel_migrations::MigrationHarness;

    let applied = applied_migration_versions(connection);
    assert!(
        applied.iter().any(|candidate| candidate == version),
        "migration {version} is not applied, so reverting through it proves nothing"
    );

    for _ in 0..applied.len() {
        let reverted = connection
            .revert_last_migration(store::MIGRATIONS)
            .expect("harness revert migration")
            .to_string();
        if reverted == version {
            return;
        }
    }
    panic!("migration {version} was never reverted");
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

pub fn apply_next_migration(connection: &mut SqliteConnection) -> String {
    use diesel_migrations::MigrationHarness;

    connection
        .run_next_migration(store::MIGRATIONS)
        .expect("harness apply next migration")
        .to_string()
}

pub fn added_names(after: &[String], before: &[String]) -> Vec<String> {
    let mut added: Vec<String> =
        after.iter().filter(|name| !before.contains(name)).cloned().collect();
    added.sort();
    added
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
pub fn seed_historical_stack_without_edges(
    connection: &mut SqliteConnection,
    stack_id: &str,
    repository_identity: &str,
) {
    diesel::sql_query(
        "INSERT INTO stack (id, repository_identity, trunk_branch, schema_version, provenance, \
         created_at, updated_at) VALUES (?, ?, 'main', 2, 'native', 1, 1)",
    )
    .bind::<Text, _>(stack_id)
    .bind::<Text, _>(repository_identity)
    .execute(connection)
    .expect("historical stack inserted");
    for (branch_name, oid_seed) in [("base", "01"), ("feature", "02")] {
        let oid = seeded_oid(oid_seed);
        diesel::sql_query(
            "INSERT INTO stack_node (stack_id, branch_name, tip_oid) VALUES (?, ?, ?)",
        )
        .bind::<Text, _>(stack_id)
        .bind::<Text, _>(branch_name)
        .bind::<Text, _>(oid.as_str())
        .execute(connection)
        .expect("historical stack node inserted");
    }
}

pub fn seed_historical_stack(
    connection: &mut SqliteConnection,
    stack_id: &str,
    repository_identity: &str,
) {
    seed_historical_stack_without_edges(connection, stack_id, repository_identity);
    let fork_oid = seeded_oid("30");
    diesel::sql_query(
        "INSERT INTO stack_edge (stack_id, child_branch, parent_branch, fork_oid, is_primary) \
         VALUES (?, 'feature', 'base', ?, 1)",
    )
    .bind::<Text, _>(stack_id)
    .bind::<Text, _>(fork_oid.as_str())
    .execute(connection)
    .expect("historical stack edge inserted");
}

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
