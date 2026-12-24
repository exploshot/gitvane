use crate::sql_support::scratch;
use serde_json::json;
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, McpServerActivation, RoleToolTemplate, RunToolGrant, ToolApproval,
    ToolApprovalScope,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, MCP_TOOL_APPROVALS, RecordKey, WriteSet};
use store::{
    clear_tool_approvals, get_tool_approval_scope, list_tool_approvals, matching_tool_approvals,
    open_app_sql_store, put_tool_approval, revoke_tool_approvals, set_server_activation,
    set_tool_approval_policy_digest, set_tool_approval_scope,
};

const REPOSITORY: &str = "directory:1:2";
const OTHER_REPOSITORY: &str = "directory:3:4";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHANGED_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const FIRST_RUN_SEED: u8 = 1;
const SECOND_RUN_SEED: u8 = 2;
const GRANT_FENCE: u64 = 1;
const GRANT_EXPIRY_MS: i64 = 1_700_000_000_000;
const SERVER: &str = "gitvane";
const UPDATED_AT_MS: i64 = 1_700_000_000_000;
const LATER_UPDATED_AT_MS: i64 = UPDATED_AT_MS + 1;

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

fn set_global_scope(runtime: &tokio::runtime::Runtime, store: &store::SqlStore) {
    runtime
        .block_on(set_tool_approval_scope(store, ToolApprovalScope::Global))
        .expect("global scope");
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
fn fresh_database_defaults_to_this_run_with_no_approved_tools() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    assert_eq!(
        runtime.block_on(get_tool_approval_scope(&store)).expect("scope"),
        ToolApprovalScope::PerRun
    );
    let matching = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("matching approvals");
    assert!(matching.is_empty());
}

#[test]
fn stored_approval_decisions_do_not_widen_execution_grant() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    set_global_scope(&runtime, &store);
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
    set_global_scope(&runtime, &store);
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
fn explicit_revocation_removes_only_the_selected_tool() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    set_global_scope(&runtime, &store);
    activate(&runtime, &store, DIGEST);
    let first = approval(ToolApprovalScope::Global, GitVaneTool::CommitDiff);
    let second = approval(ToolApprovalScope::Global, GitVaneTool::RepositoryStatus);
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &first)).expect("first approval");
    runtime.block_on(put_tool_approval(&store, REPOSITORY, &second)).expect("second approval");
    let revoked =
        runtime.block_on(revoke_tool_approvals(&store, vec![first])).expect("revoke first");
    assert_eq!(revoked, 1);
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
    set_global_scope(&runtime, &store);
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
fn activation_definition_change_revokes_approval() {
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
    runtime.block_on(set_server_activation(&store, &changed)).expect("changed activation");
    runtime.block_on(set_server_activation(&store, &first)).expect("original activation restored");
    activate(&runtime, &store, DIGEST);
    let revoked = runtime
        .block_on(matching_tool_approvals(&store, run(FIRST_RUN_SEED), REPOSITORY, DIGEST))
        .expect("approval after definition change");
    assert!(revoked.is_empty());
}

#[test]
fn global_approval_from_another_repository_cannot_revive_after_policy_round_trip() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    set_global_scope(&runtime, &store);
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
fn every_scope_is_listed_as_it_was_saved() {
    for scope in
        [ToolApprovalScope::PerRun, ToolApprovalScope::PerRepository, ToolApprovalScope::Global]
    {
        let directory = scratch();
        let store = open_app_sql_store(directory.path()).expect("store opened");
        let runtime = runtime();
        activate(&runtime, &store, DIGEST);
        runtime.block_on(set_tool_approval_scope(&store, scope)).expect("scope set");
        let saved = approval(scope, GitVaneTool::CommitDiff);
        runtime.block_on(put_tool_approval(&store, REPOSITORY, &saved)).expect("approval stored");
        let listed = runtime.block_on(list_tool_approvals(&store)).expect("saved approvals");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, REPOSITORY);
        assert_eq!(listed[0].1, saved);
        assert!(listed[0].2.is_some_and(|time| time > 0));
        runtime.block_on(put_tool_approval(&store, REPOSITORY, &saved)).expect("saved again");
        assert_eq!(runtime.block_on(list_tool_approvals(&store)).expect("same timestamp"), listed);
    }
}

fn commit_count(store: &store::SqlStore) -> u64 {
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("engine");
    let count = engine.snapshot().expect("snapshot").commit_counter().expect("counter").get();
    engine.close().expect("engine closed");
    count
}

fn save_two(runtime: &tokio::runtime::Runtime, store: &store::SqlStore) {
    set_global_scope(runtime, store);
    activate(runtime, store, DIGEST);
    for tool in [GitVaneTool::CommitDiff, GitVaneTool::RepositoryStatus] {
        let saved = approval(ToolApprovalScope::Global, tool);
        runtime.block_on(put_tool_approval(store, REPOSITORY, &saved)).expect("approval stored");
    }
}

#[test]
fn several_permissions_are_revoked_in_one_commit() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    save_two(&runtime, &store);
    let saved = runtime.block_on(list_tool_approvals(&store)).expect("saved approvals");
    let saved = saved.into_iter().map(|(_, approval, _)| approval).collect::<Vec<_>>();
    assert_eq!(saved.len(), 2);
    let before = commit_count(&store);
    let revoked = runtime.block_on(revoke_tool_approvals(&store, saved)).expect("revoked");
    assert_eq!(revoked, 2);
    assert_eq!(commit_count(&store), before + 1);
    assert!(runtime.block_on(list_tool_approvals(&store)).expect("none left").is_empty());
}

#[test]
fn an_unreadable_permission_fails_the_list_but_not_taking_back_all() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    save_two(&runtime, &store);
    let unreadable = serde_json::from_value(json!({
        "origin_repository_identity": REPOSITORY,
        "configuration_digest": DIGEST,
        "tool": "unknown_tool"
    }))
    .expect("stored row");
    let mut writes = WriteSet::new();
    writes
        .put(&MCP_TOOL_APPROVALS, &RecordKey::new().text("unknown_scope"), &unreadable)
        .expect("row staged");
    let engine = Engine::open(store.database_path(), DEFAULT_COMMIT_LIMITS).expect("engine");
    engine.submit(writes).expect("submitted").wait().expect("row written");
    engine.close().expect("engine closed");
    assert!(runtime.block_on(list_tool_approvals(&store)).is_err());
    assert_eq!(runtime.block_on(clear_tool_approvals(&store)).expect("cleared"), 3);
    assert!(runtime.block_on(list_tool_approvals(&store)).expect("none left").is_empty());
}

#[test]
fn legacy_approvals_keep_their_permissions_without_an_invented_saved_time() {
    let directory = scratch();
    let path = directory.path().join(store::DURABLE_ENGINE_FILE_NAME);
    let approval = approval(ToolApprovalScope::PerRepository, GitVaneTool::CommitDiff);
    let key = RecordKey::new()
        .text("per_repository")
        .text("")
        .text(REPOSITORY)
        .text(DIGEST)
        .text(approval.tool().wire_name())
        .text(REPOSITORY);
    let physical = [MCP_TOOL_APPROVALS.prefix().bytes, key.as_bytes()].concat();
    let payload = postcard::to_allocvec(&(REPOSITORY, DIGEST, approval.tool().wire_name()))
        .expect("legacy approval");
    let stored = [1_u64.to_be_bytes().as_slice(), &[1], &payload].concat();
    crate::legacy_records::legacy_engine(&path, 25, &[(physical, stored.clone())]);
    {
        let store = open_app_sql_store(directory.path()).expect("migrated store");
        let rows = runtime().block_on(list_tool_approvals(&store)).expect("legacy approvals");
        assert_eq!(rows, vec![(REPOSITORY.to_owned(), approval, None)]);
    }
    let records =
        crate::legacy_records::records_with_prefix(&path, MCP_TOOL_APPROVALS.prefix().bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].1, [stored.as_slice(), &[0]].concat());
    let store = open_app_sql_store(directory.path()).expect("reopen");
    let rows = runtime().block_on(list_tool_approvals(&store)).expect("still readable");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2, None);
}
