use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::agent_tooling::{McpServerActivation, ModelProvenance, ToolCallRecord};
use shared_types::repository_configuration::{ConfigurationScope, SCOPE_KEY_SEPARATOR};
use store::{
    AgentRunRecord, append_tool_call, list_server_activations, list_tool_calls, open_app_sql_store,
    put_model_provenance, put_raw_durable_blob_for_test, set_server_activation,
};

use crate::sql_support::scratch;

const REPOSITORY_IDENTITY: &str = "directory:1:2";
const SERVER: &str = "gitvane";
const TOOL: &str = "commit_diff";
const ACCOUNT_ID: &str = "01234567-89ab-cdef-0123-456789abcdef";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ALTERED_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECRET_PAYLOAD: &str = "super-secret-raw-payload";
const RUN_SEED: u8 = 7;
const RUN_TIMESTAMP: i64 = 1_700_000_000_000;
const TOOL_SEQUENCE: u64 = 1;
const TOOL_FENCE: u64 = 1;
const TOOL_ELAPSED_MS: u64 = 12;
const EXPECTED_SINGLE_ROW: i64 = 1;
const ENCODING_ONE: u8 = 1;
const ENCODING_TWO: u8 = 2;

fn configuration_key() -> String {
    format!(
        "{REPOSITORY_IDENTITY}{SCOPE_KEY_SEPARATOR}{}",
        ConfigurationScope::Repository.scope_key()
    )
}

fn legacy_configuration() -> Vec<u8> {
    let payload = json!({
        "schemaVersion": 1,
        "scope": { "kind": "repository" },
        "rules": [],
        "skills": [],
        "mcpPolicy": {
            "defaultDecision": "deny",
            "entries": [{ "server": SERVER, "tool": TOOL, "decision": "allow" }]
        }
    });
    let mut bytes = vec![ENCODING_ONE];
    bytes.extend(serde_json::to_vec(&payload).expect("legacy configuration fixture"));
    bytes
}

fn schema_two_configuration(include_server: bool) -> Vec<u8> {
    let mut payload: Value =
        serde_json::from_slice(&legacy_configuration()[1..]).expect("legacy configuration JSON");
    payload["schemaVersion"] = json!(2);
    payload["mcpServers"] = if include_server {
        json!([{
            "id": SERVER,
            "transport": "guestStdio",
            "executable": "gitvane",
            "args": [],
            "envRefs": [],
            "workdir": null
        }])
    } else {
        json!([])
    };
    let mut bytes = vec![ENCODING_TWO];
    bytes.extend(serde_json::to_vec(&payload).expect("schema two configuration fixture"));
    bytes
}

fn run_record() -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([RUN_SEED; 16]),
            run_group_id: RunGroupId::new("tooling".to_owned()).expect("run group"),
            repository_id: REPOSITORY_IDENTITY.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            created_at_ms: RUN_TIMESTAMP,
            updated_at_ms: RUN_TIMESTAMP,
            waiting_reset_at_ms: None,
        },
        source_worktree_path: None,
        task_ref: "audit".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
        resume_session_id: None,
    }
}

fn call_record(decision: Value, digest: &str) -> ToolCallRecord {
    call_record_with_sequence(decision, digest, TOOL_SEQUENCE)
}

fn call_record_with_sequence(decision: Value, digest: &str, sequence: u64) -> ToolCallRecord {
    serde_json::from_value(json!({
        "runId": run_record().run.run_id.to_hex(),
        "fence": TOOL_FENCE,
        "sequence": sequence,
        "server": SERVER,
        "tool": TOOL,
        "decision": decision,
        "argumentSha256": digest,
        "resultSha256": null,
        "elapsedMs": TOOL_ELAPSED_MS
    }))
    .expect("tool call fixture")
}

fn provenance(model: &str) -> ModelProvenance {
    serde_json::from_value(json!({
        "runId": run_record().run.run_id.to_hex(),
        "fence": TOOL_FENCE,
        "lane": "subscriptionCli",
        "accountId": ACCOUNT_ID,
        "cli": "codex",
        "cliVersion": "1.2.3",
        "modelId": model,
        "mcpProtocolVersion": "2026-07-28"
    }))
    .expect("model provenance fixture")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().build().expect("runtime")
}

#[test]
fn exact_tool_replay_is_idempotent_and_altered_digest_is_rejected() {
    let directory = scratch();
    let run = run_record();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    runtime.block_on(store.insert_agent_run(run.clone())).expect("run inserted");
    let record = call_record(json!("allowed"), DIGEST);
    runtime.block_on(append_tool_call(&store, &record)).expect("first append");
    runtime.block_on(append_tool_call(&store, &record)).expect("exact replay");
    let changed = call_record(json!("allowed"), ALTERED_DIGEST);
    assert!(matches!(
        runtime.block_on(append_tool_call(&store, &changed)),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    let listed = runtime.block_on(list_tool_calls(&store, &run.run.run_id)).expect("list calls");
    assert_eq!(listed.len(), EXPECTED_SINGLE_ROW as usize);
    assert_eq!(listed[0], record);
    let first = provenance("model-1");
    runtime.block_on(put_model_provenance(&store, &first)).expect("first provenance");
    runtime.block_on(put_model_provenance(&store, &first)).expect("provenance replay");
    assert!(matches!(
        runtime.block_on(put_model_provenance(&store, &provenance("model-2"))),
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    drop(store);
    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let reloaded = runtime.block_on(list_tool_calls(&reopened, &run.run.run_id)).expect("reload");
    assert_eq!(reloaded, vec![record]);
}

#[test]
fn denied_tool_call_is_audited_without_raw_payload_or_secret() {
    let directory = scratch();
    let run = run_record();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    runtime().block_on(store.insert_agent_run(run.clone())).expect("run inserted");
    let digest = format!("{:x}", Sha256::digest(SECRET_PAYLOAD.as_bytes()));
    let record = call_record(json!({ "denied": { "source": "repositoryPolicy" } }), &digest);
    runtime().block_on(append_tool_call(&store, &record)).expect("denial appended");
    drop(store);
    let reopened = open_app_sql_store(directory.path()).expect("reopen");
    let mut listed =
        runtime().block_on(list_tool_calls(&reopened, &run.run.run_id)).expect("audited denial");
    assert_eq!(listed.len(), EXPECTED_SINGLE_ROW as usize);
    let stored = listed.remove(0);
    let record_json = serde_json::to_string(&stored).expect("audit row JSON");
    assert_eq!(stored, record);
    assert!(!record_json.contains(SECRET_PAYLOAD));
    assert!(!record_json.contains("arguments"));
    assert!(!record_json.contains("resultPayload"));
    assert_eq!(stored.argument_sha256(), digest);
    assert_eq!(stored.result_sha256(), None);
}

#[test]
fn server_activation_persists_only_validated_definition_identity() {
    let directory = scratch();
    let activation: McpServerActivation = serde_json::from_value(json!({
        "repositoryIdentity": REPOSITORY_IDENTITY,
        "serverId": SERVER,
        "definitionDigest": DIGEST,
        "active": true,
        "updatedAtMs": RUN_TIMESTAMP
    }))
    .expect("activation fixture");
    let store = open_app_sql_store(directory.path()).expect("store opened");
    runtime().block_on(set_server_activation(&store, &activation)).expect("activation stored");
    let stored = runtime()
        .block_on(list_server_activations(&store, REPOSITORY_IDENTITY))
        .expect("activations listed");
    assert_eq!(stored, vec![activation]);
}

#[test]
fn activated_servers_and_repository_configuration_are_loaded_for_admission() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let key = configuration_key();
    put_raw_durable_blob_for_test(
        &store,
        &store::engine::REPOSITORY_CONFIGURATION,
        &store::engine::RecordKey::new().text(REPOSITORY_IDENTITY).text(&key),
        &key,
        &schema_two_configuration(true),
    )
    .expect("configuration stored");
    let activation: McpServerActivation = serde_json::from_value(json!({
        "repositoryIdentity": REPOSITORY_IDENTITY,
        "serverId": SERVER,
        "definitionDigest": DIGEST,
        "active": true,
        "updatedAtMs": RUN_TIMESTAMP,
    }))
    .expect("activation");
    let runtime = runtime();
    runtime.block_on(set_server_activation(&store, &activation)).expect("activation stored");
    let activations = runtime
        .block_on(list_server_activations(&store, REPOSITORY_IDENTITY))
        .expect("activations");
    assert_eq!(activations.len(), EXPECTED_SINGLE_ROW as usize);
    assert_eq!(activations[0], activation);
    let layers = runtime
        .block_on(store.list_repository_configurations(REPOSITORY_IDENTITY))
        .expect("configuration layers");
    assert_eq!(layers.len(), EXPECTED_SINGLE_ROW as usize);
    assert_eq!(layers[0].mcp_servers().len(), EXPECTED_SINGLE_ROW as usize);
    assert_eq!(layers[0].mcp_servers()[0].id, SERVER);
}
