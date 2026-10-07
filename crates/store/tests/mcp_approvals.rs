use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use diesel_migrations::MigrationHarness;
use serde_json::json;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, McpServerActivation, RoleToolTemplate, RunToolGrant, ToolApproval,
    ToolApprovalScope,
};
use store::{
    MIGRATIONS, get_tool_approval_scope, matching_tool_approvals, open_app_sql_store,
    put_tool_approval, revoke_tool_approval, set_server_activation,
    set_tool_approval_policy_digest, set_tool_approval_scope,
};

use crate::sql_support::{
    applied_migration_versions, created_table_names, expected_migration_versions, migration_number,
    open_in, revert_after, scratch, user_table_names,
};

const MIGRATION_VERSION: &str = "00000000000072";
const UP_SQL: &str = include_str!("../migrations/00000000000072_mcp_approval_scope/up.sql");
const APPROVAL_TABLE: &str = "mcp_tool_approvals";
const SCOPE_TABLE: &str = "mcp_approval_scope";
const POLICY_DIGEST_TABLE: &str = "mcp_approval_policy_digests";
const BOUNDARY_TABLE: &str = "mcp_approval_boundaries";
const APPROVAL_TABLE_COUNT: usize = 4;
const REPOSITORY: &str = "directory:1:2";
const OTHER_REPOSITORY: &str = "directory:3:4";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHANGED_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST_RUN_SEED: u8 = 1;
const SECOND_RUN_SEED: u8 = 2;
const GRANT_FENCE: u64 = 1;
const GRANT_EXPIRY_MS: i64 = 1_700_000_000_000;
const REJECT_SCOPE_UPDATE: &str = "CREATE TRIGGER reject_scope_update BEFORE UPDATE OF scope ON mcp_approval_scope BEGIN SELECT RAISE(ABORT, 'scope update rejected'); END";
const REJECT_ACTIVATION_UPDATE: &str = "CREATE TRIGGER reject_activation_update BEFORE UPDATE ON mcp_server_activations BEGIN SELECT RAISE(ABORT, 'activation update rejected'); END";
const DROP_ACTIVATION_TRIGGER: &str = "DROP TRIGGER reject_activation_update";
const DELETE_SCOPE_SINGLETON: &str = "DELETE FROM mcp_approval_scope";
const COUNT_APPROVALS: &str = "SELECT COUNT(*) AS count FROM mcp_tool_approvals";
const SERVER: &str = "gitvane";
const UPDATED_AT_MS: i64 = 1_700_000_000_000;
const LATER_UPDATED_AT_MS: i64 = UPDATED_AT_MS + 1;
const EXPECTED_SINGLE_APPROVAL: i64 = 1;

#[test]
fn approval_migration_declares_exactly_the_tables_it_reverts() {
    let declared = created_table_names(UP_SQL);
    assert_eq!(declared.len(), APPROVAL_TABLE_COUNT);
    for table in [SCOPE_TABLE, APPROVAL_TABLE, POLICY_DIGEST_TABLE, BOUNDARY_TABLE] {
        assert!(declared.contains(&table.to_owned()));
    }
}

#[derive(QueryableByName)]
struct ApprovalCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn activation(repository_identity: &str, digest: &str, updated_at_ms: i64) -> McpServerActivation {
    serde_json::from_value(json!({
        "repositoryIdentity": repository_identity,
        "serverId": SERVER,
        "definitionDigest": digest,
        "active": true,
        "updatedAtMs": updated_at_ms
    }))
    .expect("activation fixture")
}

fn activate(runtime: &tokio::runtime::Runtime, store: &store::SqlStore, digest: &str) {
    runtime
        .block_on(set_tool_approval_policy_digest(store, REPOSITORY, digest))
        .expect("policy activated");
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().build().expect("runtime")
}

fn run(seed: u8) -> AgentRunId {
    AgentRunId::from_bytes([seed; 16])
}

fn approval(scope: ToolApprovalScope, tool: GitVaneTool) -> ToolApproval {
    let (run_id, repository_identity) = match scope {
        ToolApprovalScope::Global => (None, None),
        ToolApprovalScope::PerRepository => (None, Some(REPOSITORY.to_owned())),
        ToolApprovalScope::PerRun => (Some(run(FIRST_RUN_SEED)), Some(REPOSITORY.to_owned())),
    };
    ToolApproval::new(scope, run_id, repository_identity, DIGEST.to_owned(), tool)
        .expect("approval fixture")
}

#[test]
fn approval_dto_rejects_scope_and_digest_mismatches_on_the_wire() {
    let wrong_scope = json!({
        "scope": "global",
        "runId": run(FIRST_RUN_SEED).to_hex(),
        "repositoryIdentity": null,
        "configurationDigest": DIGEST,
        "tool": "commit_diff"
    });
    assert!(serde_json::from_value::<ToolApproval>(wrong_scope).is_err());
    let wrong_digest = json!({
        "scope": "global",
        "runId": null,
        "repositoryIdentity": null,
        "configurationDigest": "stale",
        "tool": "commit_diff"
    });
    assert!(serde_json::from_value::<ToolApproval>(wrong_digest).is_err());
}

#[test]
fn migration_72_creates_and_reverts_approval_tables() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    let latest = embedded.last().expect("latest embedded migration");
    let latest_version = latest.name().version().to_string();
    let latest_count = migration_number(&latest_version);
    assert!(latest_count >= migration_number(MIGRATION_VERSION));
    let embedded_versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    assert_eq!(embedded_versions, expected_migration_versions());
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions, embedded_versions);
    assert_eq!(versions.last(), Some(&latest_version));
    revert_after(&mut connection, MIGRATION_VERSION);
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions.last().map(String::as_str), Some(MIGRATION_VERSION));
    let tables = user_table_names(&mut connection);
    assert!(tables.len() > APPROVAL_TABLE_COUNT);
    assert!(tables.iter().any(|name| name == SCOPE_TABLE));
    assert!(tables.iter().any(|name| name == APPROVAL_TABLE));
    assert!(tables.iter().any(|name| name == POLICY_DIGEST_TABLE));
    assert!(tables.iter().any(|name| name == BOUNDARY_TABLE));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert approvals");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let reverted_tables = user_table_names(&mut connection);
    assert_eq!(reverted_tables.len() + APPROVAL_TABLE_COUNT, tables.len());
    assert!(reverted_tables.iter().all(|name| name != SCOPE_TABLE
        && name != APPROVAL_TABLE
        && name != POLICY_DIGEST_TABLE
        && name != BOUNDARY_TABLE));
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply approvals");
    assert_eq!(applied.to_string(), MIGRATION_VERSION);
    assert_eq!(user_table_names(&mut connection), tables);
}

#[test]
fn fresh_database_defaults_to_global_with_no_approved_tools() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    assert_eq!(
        runtime.block_on(get_tool_approval_scope(&store)).expect("scope"),
        ToolApprovalScope::Global
    );
    let matching = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("matching approvals");
    assert!(matching.is_empty());
}

#[test]
fn global_approval_matches_across_runs_and_repositories() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy activated");
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    let first = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("first match");
    let second = runtime
        .block_on(matching_tool_approvals(&store, run(SECOND_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("second match");
    assert_eq!(first, vec![GitVaneTool::CommitDiff]);
    assert_eq!(second, vec![GitVaneTool::CommitDiff]);
}

#[test]
fn stored_approval_decisions_do_not_widen_execution_grant() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitProposal);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    let prompt_suppressed: Vec<GitVaneTool> = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("prompt suppression lookup");
    let role_policy = RoleToolTemplate::new(AgentRole::Reviewer);
    let execution_grant = RunToolGrant::new(
        run(FIRST_RUN_SEED),
        GRANT_FENCE,
        DIGEST.to_owned(),
        role_policy.tools().to_vec(),
        GRANT_EXPIRY_MS,
    )
    .expect("separate execution grant");
    assert_eq!(prompt_suppressed, vec![GitVaneTool::CommitProposal]);
    assert_eq!(execution_grant.approved_tools(), role_policy.tools());
    assert!(!execution_grant.approved_tools().contains(&GitVaneTool::CommitProposal));
}

#[test]
fn repository_approval_matches_only_its_repository() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("scope set");
    let approval = approval(ToolApprovalScope::PerRepository, GitVaneTool::RepositoryStatus);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    let same_repository = runtime
        .block_on(matching_tool_approvals(&store, run(SECOND_RUN_SEED), REPOSITORY, DIGEST))
        .expect("repository match");
    let other_repository = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("other match");
    assert_eq!(same_repository, vec![GitVaneTool::RepositoryStatus]);
    assert!(other_repository.is_empty());
}

#[test]
fn run_approval_matches_only_its_run_and_repository() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRun))
        .expect("scope set");
    let approval = approval(ToolApprovalScope::PerRun, GitVaneTool::CommitProposal);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    let same_run = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("run match");
    let other_run = runtime
        .block_on(matching_tool_approvals(&store, run(SECOND_RUN_SEED), REPOSITORY, DIGEST))
        .expect("other run");
    let other_repository = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("other repository");
    assert_eq!(same_run, vec![GitVaneTool::CommitProposal]);
    assert!(other_run.is_empty());
    assert!(other_repository.is_empty());
}

#[test]
fn narrowing_scope_revokes_broader_approvals_and_rejects_stale_writes() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let global = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &global)).expect("global approval");
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("repository scope");
    assert!(runtime.block_on(put_tool_approval(&store, REPOSITORY, &global)).is_err());
    let after_first_change = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("repository match");
    assert!(after_first_change.is_empty());
    let repository = approval(ToolApprovalScope::PerRepository, GitVaneTool::CommitDiff);
    runtime
        .block_on(put_tool_approval(&store, REPOSITORY, &repository))
        .expect("repository approval");
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRun))
        .expect("run scope");
    let after_second_change = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("run match");
    assert!(after_second_change.is_empty());
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::Global))
        .expect("global scope");
    let after_widening = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("global match");
    assert!(after_widening.is_empty());
}

#[test]
fn failed_scope_update_preserves_prior_scope_and_approvals() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let global = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &global)).expect("global approval");
    let mut connection = open_in(directory.path());
    connection.batch_execute(REJECT_SCOPE_UPDATE).expect("failure trigger installed");
    let failure = runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect_err("scope update rejected");
    assert!(matches!(failure, Error::Store { .. }));
    assert_eq!(
        runtime.block_on(get_tool_approval_scope(&store)).expect("scope"),
        ToolApprovalScope::Global
    );
    let retained = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("prior approval");
    assert_eq!(retained, vec![GitVaneTool::CommitDiff]);
}

#[test]
fn explicit_revocation_removes_only_the_selected_tool() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let first = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    let second = approval(ToolApprovalScope::Global, GitVaneTool::RepositoryStatus);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &first)).expect("first approval");
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &second)).expect("second approval");
    runtime.block_on(revoke_tool_approval(&store, REPOSITORY, &first)).expect("revoke first");
    let matching = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("remaining approval");
    assert_eq!(matching, vec![GitVaneTool::RepositoryStatus]);
}

#[test]
fn changed_digest_prunes_old_approval_so_it_cannot_revive() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    activate(&runtime, &store, CHANGED_DIGEST);
    let changed = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, CHANGED_DIGEST))
        .expect("changed policy lookup");
    assert!(changed.is_empty());
    activate(&runtime, &store, DIGEST);
    let restored = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("restored policy lookup");
    assert!(restored.is_empty());
}

#[test]
fn policy_digest_round_trip_without_lookup_revokes_old_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    let prior = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("prior approval");
    assert_eq!(prior, vec![GitVaneTool::CommitDiff]);
    activate(&runtime, &store, CHANGED_DIGEST);
    let stale = runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval));
    assert!(matches!(
        stale,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    activate(&runtime, &store, DIGEST);
    let restored = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("restored policy lookup");
    assert!(restored.is_empty());
}

#[test]
fn activation_definition_change_revokes_approval_in_the_same_transaction() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("scope set");
    let first = activation(REPOSITORY, DIGEST, UPDATED_AT_MS);
    runtime.block_on(set_server_activation(&store, &first)).expect("first activation");
    activate(&runtime, &store, DIGEST);
    let stored = approval(ToolApprovalScope::PerRepository, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("approval stored");
    let changed = activation(REPOSITORY, CHANGED_DIGEST, LATER_UPDATED_AT_MS);
    let mut connection = open_in(directory.path());
    connection.batch_execute(REJECT_ACTIVATION_UPDATE).expect("failure trigger installed");
    let failure = runtime.block_on(set_server_activation(&store, &changed));
    assert!(matches!(failure, Err(Error::Store { .. })));
    let retained = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("approval after rollback");
    assert_eq!(retained, vec![GitVaneTool::CommitDiff]);
    connection.batch_execute(DROP_ACTIVATION_TRIGGER).expect("trigger removed");
    runtime.block_on(set_server_activation(&store, &changed)).expect("changed activation");
    runtime.block_on(set_server_activation(&store, &first)).expect("original activation restored");
    activate(&runtime, &store, DIGEST);
    let revoked = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("approval after definition change");
    assert!(revoked.is_empty());
}

#[test]
fn first_activation_preserves_approval_for_the_active_policy_digest() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let stored = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("approval stored");
    let first = activation(REPOSITORY, DIGEST, UPDATED_AT_MS);
    runtime.block_on(set_server_activation(&store, &first)).expect("first activation");
    let matching = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("approval after first activation");
    assert_eq!(matching, vec![GitVaneTool::CommitDiff]);
}

#[test]
fn policy_digest_change_prunes_only_its_repository_approvals() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy activated");
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("scope set");
    let first = approval(ToolApprovalScope::PerRepository, GitVaneTool::CommitDiff);
    let second = ToolApproval::new(
        ToolApprovalScope::PerRepository,
        None,
        Some(OTHER_REPOSITORY.to_owned()),
        DIGEST.to_owned(),
        GitVaneTool::RepositoryStatus,
    )
    .expect("other approval fixture");
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &first)).expect("first approval");
    runtime
        .block_on(put_tool_approval(&store, OTHER_REPOSITORY, &second))
        .expect("second approval");
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, CHANGED_DIGEST))
        .expect("other policy changed");
    let retained = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("first repository lookup");
    assert_eq!(retained, vec![GitVaneTool::CommitDiff]);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy restored");
    let pruned = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("other repository lookup");
    assert!(pruned.is_empty());
}

#[test]
fn missing_scope_singleton_rejects_digest_update_without_pruning() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let stored = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("approval stored");
    let mut connection = open_in(directory.path());
    connection.batch_execute(DELETE_SCOPE_SINGLETON).expect("scope singleton removed");
    let failure =
        runtime.block_on(set_tool_approval_policy_digest(&store, REPOSITORY, CHANGED_DIGEST));
    assert!(matches!(failure, Err(Error::Store { .. })));
    let count = diesel::sql_query(COUNT_APPROVALS)
        .get_result::<ApprovalCount>(&mut connection)
        .expect("approval count")
        .count;
    assert_eq!(count, EXPECTED_SINGLE_APPROVAL);
}

#[test]
fn configured_scope_and_approval_survive_reopen() {
    let directory = scratch();
    let runtime = runtime();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("scope set");
    let approval = approval(ToolApprovalScope::PerRepository, GitVaneTool::ConflictProposal);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &approval)).expect("approval stored");
    runtime.block_on(store.close()).expect("store closed");
    drop(store);
    let reopened = open_app_sql_store(directory.path()).expect("store reopened");
    assert_eq!(
        runtime.block_on(get_tool_approval_scope(&reopened)).expect("scope"),
        ToolApprovalScope::PerRepository
    );
    let matching = runtime
        .block_on(matching_tool_approvals(&reopened, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("matching after reopen");
    assert_eq!(matching, vec![GitVaneTool::ConflictProposal]);
}

#[test]
fn first_activation_invalidates_existing_approval_and_policy_digest() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let stored = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("approval stored");
    let first = activation(REPOSITORY, CHANGED_DIGEST, UPDATED_AT_MS);
    runtime.block_on(set_server_activation(&store, &first)).expect("first activation");
    let before_reactivation = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("inactive policy lookup");
    assert!(before_reactivation.is_empty());
    assert!(matches!(
        runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    activate(&runtime, &store, DIGEST);
    let after_reactivation = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("restored policy lookup");
    assert!(after_reactivation.is_empty());
}

#[test]
fn global_approval_from_another_repository_cannot_revive_after_policy_round_trip() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy activated");
    let stored = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("approval stored");
    let visible = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("initial global match");
    assert_eq!(visible, vec![GitVaneTool::CommitDiff]);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, CHANGED_DIGEST))
        .expect("other policy changed");
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy restored");
    let invalidated = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("other repository lookup");
    assert!(invalidated.is_empty());
    let retained = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("origin repository lookup");
    assert_eq!(retained, vec![GitVaneTool::CommitDiff]);
    runtime.block_on(store.close()).expect("store closed");
    drop(store);
    let reopened = open_app_sql_store(directory.path()).expect("store reopened");
    let after_reopen = runtime
        .block_on(matching_tool_approvals(&reopened, run(FIRST_RUN_SEED), OTHER_REPOSITORY, DIGEST))
        .expect("other repository lookup after reopen");
    assert!(after_reopen.is_empty());
}

#[test]
fn revoking_global_approval_preserves_another_repository_origin() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_policy_digest(&store, OTHER_REPOSITORY, DIGEST))
        .expect("other policy activated");
    let stored = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &stored)).expect("first approval");
    runtime
        .block_on(put_tool_approval(&store, OTHER_REPOSITORY, &stored))
        .expect("second approval");
    runtime
        .block_on(revoke_tool_approval(&store, OTHER_REPOSITORY, &stored))
        .expect("other approval revoked");
    let retained = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("origin repository lookup");
    assert_eq!(retained, vec![GitVaneTool::CommitDiff]);
}
