use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel_migrations::MigrationHarness;
use serde_json::json;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{GitVaneTool, RunToolGrant, ToolApproval, ToolApprovalScope};
use store::{
    MIGRATIONS, get_tool_approval_scope, matching_tool_approvals, open_app_sql_store,
    put_tool_approval, revoke_tool_approval, set_tool_approval_policy_digest,
    set_tool_approval_scope,
};

use crate::sql_support::{applied_migration_versions, open_in, scratch, user_table_names};

const MIGRATION_VERSION: &str = "00000000000072";
const MIGRATION_COUNT: usize = 72;
const APPROVAL_TABLE: &str = "mcp_tool_approvals";
const SCOPE_TABLE: &str = "mcp_approval_scope";
const REPOSITORY: &str = "directory:1:2";
const OTHER_REPOSITORY: &str = "directory:3:4";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHANGED_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST_RUN_SEED: u8 = 1;
const SECOND_RUN_SEED: u8 = 2;
const GRANT_FENCE: u64 = 1;
const GRANT_EXPIRY_MS: i64 = 1_700_000_000_000;
const REJECT_SCOPE_UPDATE: &str = "CREATE TRIGGER reject_scope_update BEFORE UPDATE OF scope ON mcp_approval_scope BEGIN SELECT RAISE(ABORT, 'scope update rejected'); END";

fn activate(runtime: &tokio::runtime::Runtime, store: &store::SqlStore, digest: &str) {
    runtime.block_on(set_tool_approval_policy_digest(store, digest)).expect("policy activated");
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
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions.len(), MIGRATION_COUNT);
    assert_eq!(versions.last().map(String::as_str), Some(MIGRATION_VERSION));
    let tables = user_table_names(&mut connection);
    assert!(tables.len() >= 2);
    assert!(tables.iter().any(|name| name == SCOPE_TABLE));
    assert!(tables.iter().any(|name| name == APPROVAL_TABLE));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert approvals");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let tables = user_table_names(&mut connection);
    assert!(tables.len() >= 1);
    assert!(tables.iter().all(|name| name != SCOPE_TABLE && name != APPROVAL_TABLE));
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply approvals");
    assert_eq!(applied.to_string(), MIGRATION_VERSION);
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
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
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
fn stored_approval_suppresses_prompt_without_execution_grant() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    activate(&runtime, &store, DIGEST);
    let approval = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
    let prompt_suppressed: Vec<GitVaneTool> = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("prompt suppression lookup");
    let execution_grant = RunToolGrant::new(
        run(FIRST_RUN_SEED),
        GRANT_FENCE,
        DIGEST.to_owned(),
        Vec::new(),
        GRANT_EXPIRY_MS,
    )
    .expect("separate execution grant");
    assert_eq!(prompt_suppressed, vec![GitVaneTool::CommitDiff]);
    assert!(!execution_grant.approved_tools().contains(&GitVaneTool::CommitDiff));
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
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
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
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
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
    runtime.block_on(put_tool_approval(&store, &global)).expect("global approval");
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("repository scope");
    assert!(runtime.block_on(put_tool_approval(&store, &global)).is_err());
    let after_first_change = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("repository match");
    assert!(after_first_change.is_empty());
    let repository = approval(ToolApprovalScope::PerRepository, GitVaneTool::CommitDiff);
    runtime.block_on(put_tool_approval(&store, &repository)).expect("repository approval");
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
    runtime.block_on(put_tool_approval(&store, &global)).expect("global approval");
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
    runtime.block_on(put_tool_approval(&store, &first)).expect("first approval");
    runtime.block_on(put_tool_approval(&store, &second)).expect("second approval");
    runtime.block_on(revoke_tool_approval(&store, &first)).expect("revoke first");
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
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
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
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
    let prior = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("prior approval");
    assert_eq!(prior, vec![GitVaneTool::CommitDiff]);
    activate(&runtime, &store, CHANGED_DIGEST);
    let stale = runtime.block_on(put_tool_approval(&store, &approval));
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
fn configured_scope_and_approval_survive_reopen() {
    let directory = scratch();
    let runtime = runtime();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    activate(&runtime, &store, DIGEST);
    runtime
        .block_on(set_tool_approval_scope(&store, ToolApprovalScope::PerRepository))
        .expect("scope set");
    let approval = approval(ToolApprovalScope::PerRepository, GitVaneTool::ConflictProposal);
    runtime.block_on(put_tool_approval(&store, &approval)).expect("approval stored");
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
