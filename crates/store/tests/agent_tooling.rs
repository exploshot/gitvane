use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Text};
use diesel_migrations::MigrationHarness;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::agent_tooling::{McpServerActivation, ModelProvenance, ToolCallRecord};
use shared_types::repository_configuration::{
    ConfigurationScope, RepositoryConfiguration, SCOPE_KEY_SEPARATOR,
};
use store::{
    AgentRunRecord, AgentRunRepository, MAX_TOOL_CALLS_PER_RUN, MIGRATIONS, append_tool_call,
    list_server_activations, list_tool_calls, open_app_sql_store, open_migrated,
    put_model_provenance, set_server_activation, sql_database_path,
};

use crate::sql_support::{
    applied_migration_versions, migration_number, open_in, revert_after, scratch, user_table_names,
};

const MIGRATION_VERSION: &str = "00000000000071";
const PREVIOUS_MIGRATION_VERSION: &str = "00000000000070";
const APPROVAL_MIGRATION_VERSION: &str = "00000000000072";
const MIGRATION_COUNT: usize = crate::sql_support::EMBEDDED_MIGRATION_COUNT;
const ADDED_TABLES: [&str; 4] = [
    "agent_run_provenance",
    "agent_tool_calls",
    "mcp_server_activations",
    "repository_configuration_legacy_keys",
];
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
const FIRST_SEQUENCE: i64 = 1;
const NEXT_SEQUENCE: i64 = MAX_TOOL_CALLS_PER_RUN + 1;

#[derive(QueryableByName)]
struct PayloadRow {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

#[derive(QueryableByName)]
struct LegacyPayloadRow {
    #[diesel(sql_type = Binary)]
    original_payload: Vec<u8>,
    #[diesel(sql_type = Binary)]
    upgraded_payload: Vec<u8>,
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    record_json: String,
}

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

fn insert_configuration(connection: &mut diesel::SqliteConnection, key: &str, payload: &[u8]) {
    diesel::sql_query(
        "INSERT INTO durable_repository_configuration (record_key, payload) VALUES (?, ?)",
    )
    .bind::<Text, _>(key)
    .bind::<Binary, _>(payload)
    .execute(connection)
    .expect("configuration fixture inserted");
}

fn stored_configuration(connection: &mut diesel::SqliteConnection, key: &str) -> Vec<u8> {
    diesel::sql_query("SELECT payload FROM durable_repository_configuration WHERE record_key = ?")
        .bind::<Text, _>(key)
        .get_result::<PayloadRow>(connection)
        .expect("configuration fixture read")
        .payload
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

#[test]
fn tooling_migration_rejects_unknown_field_in_prefix_one_payload() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    let mut payload: Value =
        serde_json::from_slice(&legacy_configuration()[1..]).expect("legacy configuration JSON");
    payload["scope"]["unexpected"] = json!(true);
    let mut invalid = vec![ENCODING_ONE];
    invalid.extend(serde_json::to_vec(&payload).expect("unknown field fixture"));
    insert_configuration(&mut connection, &key, &invalid);
    assert!(connection.run_next_migration(MIGRATIONS).is_err());
    assert_eq!(stored_configuration(&mut connection, &key), invalid);
    let versions = applied_migration_versions(&mut connection);
    assert!(!versions.is_empty());
    assert_eq!(versions.last().map(String::as_str), Some(PREVIOUS_MIGRATION_VERSION));
}

#[test]
fn tooling_migration_rejects_allow_as_default_decision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    let mut payload: Value =
        serde_json::from_slice(&legacy_configuration()[1..]).expect("legacy configuration JSON");
    payload["mcpPolicy"]["defaultDecision"] = json!("allow");
    let mut invalid = vec![ENCODING_ONE];
    invalid.extend(serde_json::to_vec(&payload).expect("allow default fixture"));
    insert_configuration(&mut connection, &key, &invalid);
    assert!(connection.run_next_migration(MIGRATIONS).is_err());
    assert_eq!(stored_configuration(&mut connection, &key), invalid);
    let versions = applied_migration_versions(&mut connection);
    assert!(!versions.is_empty());
    assert_eq!(versions.last().map(String::as_str), Some(PREVIOUS_MIGRATION_VERSION));
}

#[test]
fn tooling_migration_rejects_unknown_policy_entry_decision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    let mut payload: Value =
        serde_json::from_slice(&legacy_configuration()[1..]).expect("legacy configuration JSON");
    payload["mcpPolicy"]["entries"][0]["decision"] = json!("ask");
    let mut invalid = vec![ENCODING_ONE];
    invalid.extend(serde_json::to_vec(&payload).expect("unknown decision fixture"));
    insert_configuration(&mut connection, &key, &invalid);
    assert!(connection.run_next_migration(MIGRATIONS).is_err());
    assert_eq!(stored_configuration(&mut connection, &key), invalid);
    let versions = applied_migration_versions(&mut connection);
    assert!(!versions.is_empty());
    assert_eq!(versions.last().map(String::as_str), Some(PREVIOUS_MIGRATION_VERSION));
}

#[test]
fn tooling_migration_restores_encoding_one_schema_two_bytes_on_downgrade() {
    for include_server in [false, true] {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, MIGRATION_VERSION);
        connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
        let key = configuration_key();
        let mut original = schema_two_configuration(include_server);
        original[0] = ENCODING_ONE;
        insert_configuration(&mut connection, &key, &original);
        connection.run_next_migration(MIGRATIONS).expect("apply tooling");
        let upgraded = stored_configuration(&mut connection, &key);
        assert_eq!(upgraded.first(), Some(&ENCODING_TWO));
        assert_eq!(&upgraded[1..], &original[1..]);
        let legacy = diesel::sql_query(
            "SELECT original_payload, upgraded_payload \
             FROM repository_configuration_legacy_keys WHERE record_key = ?",
        )
        .bind::<Text, _>(&key)
        .get_result::<LegacyPayloadRow>(&mut connection)
        .expect("original payload recorded");
        assert_eq!(legacy.original_payload, original);
        assert_eq!(legacy.upgraded_payload, upgraded);
        connection.revert_last_migration(MIGRATIONS).expect("revert tooling again");
        assert_eq!(stored_configuration(&mut connection, &key), original);
    }
}

#[test]
fn tooling_migration_preserves_schema_two_payload_on_downgrade() {
    for include_server in [false, true] {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, MIGRATION_VERSION);
        connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
        let key = configuration_key();
        let original = schema_two_configuration(include_server);
        insert_configuration(&mut connection, &key, &original);
        connection.run_next_migration(MIGRATIONS).expect("apply tooling");
        assert_eq!(stored_configuration(&mut connection, &key), original);
        connection.revert_last_migration(MIGRATIONS).expect("revert tooling again");
        assert_eq!(stored_configuration(&mut connection, &key), original);
    }
}

#[test]
fn tooling_migration_restores_noncanonical_schema_one_bytes_on_downgrade() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    let payload: Value =
        serde_json::from_slice(&legacy_configuration()[1..]).expect("legacy configuration JSON");
    let mut original = vec![ENCODING_ONE];
    original.extend(serde_json::to_vec_pretty(&payload).expect("spaced configuration fixture"));
    assert_ne!(original, legacy_configuration());
    insert_configuration(&mut connection, &key, &original);
    connection.run_next_migration(MIGRATIONS).expect("apply tooling");
    let upgraded = stored_configuration(&mut connection, &key);
    assert_eq!(upgraded.first(), Some(&ENCODING_TWO));
    assert_ne!(upgraded, original);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling again");
    assert_eq!(stored_configuration(&mut connection, &key), original);
}

#[test]
fn tooling_migration_rejects_downgrade_after_upgraded_payload_changes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    insert_configuration(&mut connection, &key, &legacy_configuration());
    connection.run_next_migration(MIGRATIONS).expect("apply tooling");
    let mut edited = stored_configuration(&mut connection, &key);
    edited.push(b' ');
    diesel::sql_query(
        "UPDATE durable_repository_configuration SET payload = ? WHERE record_key = ?",
    )
    .bind::<Binary, _>(edited.as_slice())
    .bind::<Text, _>(&key)
    .execute(&mut connection)
    .expect("edit upgraded configuration");
    assert!(connection.revert_last_migration(MIGRATIONS).is_err());
    assert_eq!(stored_configuration(&mut connection, &key), edited);
    let versions = applied_migration_versions(&mut connection);
    assert!(!versions.is_empty());
    assert_eq!(versions.last().map(String::as_str), Some(MIGRATION_VERSION));
}

#[test]
fn tool_call_cap_accepts_boundary_and_rejects_next_append() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let run = run_record();
    AgentRunRepository::insert(&mut connection, &run).expect("run inserted");
    let first = call_record(json!("allowed"), DIGEST);
    let record_json = serde_json::to_string(&first).expect("tool call JSON");
    diesel::sql_query(
        "WITH RECURSIVE sequence(number) AS (
            SELECT ? UNION ALL SELECT number + 1 FROM sequence WHERE number < ?
        )
        INSERT INTO agent_tool_calls (run_id, sequence, fence, record_json)
        SELECT ?, number, ?, json_set(?, '$.sequence', number) FROM sequence",
    )
    .bind::<BigInt, _>(FIRST_SEQUENCE)
    .bind::<BigInt, _>(MAX_TOOL_CALLS_PER_RUN - 1)
    .bind::<Text, _>(run.run.run_id.to_hex())
    .bind::<BigInt, _>(TOOL_FENCE as i64)
    .bind::<Text, _>(record_json)
    .execute(&mut connection)
    .expect("seed tool calls");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
    let boundary =
        call_record_with_sequence(json!("allowed"), DIGEST, MAX_TOOL_CALLS_PER_RUN as u64);
    runtime.block_on(append_tool_call(&store, &boundary)).expect("boundary append");
    runtime.block_on(append_tool_call(&store, &boundary)).expect("boundary replay");
    let overflow = call_record_with_sequence(json!("allowed"), DIGEST, NEXT_SEQUENCE as u64);
    assert!(matches!(
        runtime.block_on(append_tool_call(&store, &overflow)),
        Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded })
    ));
    let calls = runtime.block_on(list_tool_calls(&store, &run.run.run_id)).expect("bounded list");
    assert_eq!(calls.len(), MAX_TOOL_CALLS_PER_RUN as usize);
    assert_eq!(calls.last(), Some(&boundary));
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
fn tooling_migration_upgrades_nonempty_v1_policy_and_survives_reopen() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, APPROVAL_MIGRATION_VERSION);
    let approval = connection.revert_last_migration(MIGRATIONS).expect("revert approval scope");
    assert_eq!(approval.to_string(), APPROVAL_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let key = configuration_key();
    insert_configuration(&mut connection, &key, &legacy_configuration());
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply tooling");
    assert_eq!(applied.to_string(), MIGRATION_VERSION);
    let legacy = diesel::sql_query(
        "SELECT original_payload, upgraded_payload \
         FROM repository_configuration_legacy_keys WHERE record_key = ?",
    )
    .bind::<Text, _>(&key)
    .get_result::<LegacyPayloadRow>(&mut connection)
    .expect("legacy payload recorded");
    assert_eq!(legacy.original_payload, legacy_configuration());
    assert_eq!(legacy.upgraded_payload, stored_configuration(&mut connection, &key));
    let tables = user_table_names(&mut connection);
    assert!(tables.len() >= ADDED_TABLES.len());
    for table in ADDED_TABLES {
        assert!(tables.iter().any(|name| name == table));
    }
    drop(connection);

    let mut reopened = open_migrated(&sql_database_path(directory.path())).expect("reopen");
    let payload = stored_configuration(&mut reopened, &key);
    assert_eq!(payload.first(), Some(&ENCODING_TWO));
    let configuration: RepositoryConfiguration =
        serde_json::from_slice(&payload[1..]).expect("upgraded configuration");
    assert_eq!(configuration.schema_version(), 2);
    assert_eq!(configuration.mcp_policy().entries.len(), EXPECTED_SINGLE_ROW as usize);
    assert!(configuration.mcp_policy().permits(SERVER, TOOL));
    assert!(configuration.mcp_servers().is_empty());
    revert_after(&mut reopened, APPROVAL_MIGRATION_VERSION);
    let approval = reopened.revert_last_migration(MIGRATIONS).expect("revert approval scope");
    assert_eq!(approval.to_string(), APPROVAL_MIGRATION_VERSION);
    let reverted = reopened.revert_last_migration(MIGRATIONS).expect("revert tooling");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let downgraded = stored_configuration(&mut reopened, &key);
    assert_eq!(downgraded.first(), Some(&ENCODING_ONE));
    let legacy: Value = serde_json::from_slice(&downgraded[1..]).expect("downgraded policy");
    assert_eq!(legacy["schemaVersion"], json!(1));
    assert_eq!(
        legacy["mcpPolicy"]["entries"].as_array().expect("policy entries").len(),
        EXPECTED_SINGLE_ROW as usize
    );
    assert!(legacy.get("mcpServers").is_none());
}

#[test]
fn tooling_migration_rejects_unknown_payload_and_rolls_back_every_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, APPROVAL_MIGRATION_VERSION);
    let approval = connection.revert_last_migration(MIGRATIONS).expect("revert approval scope");
    assert_eq!(approval.to_string(), APPROVAL_MIGRATION_VERSION);
    connection.revert_last_migration(MIGRATIONS).expect("revert tooling");
    let key = configuration_key();
    let valid = legacy_configuration();
    insert_configuration(&mut connection, &key, &valid);
    let invalid_key = format!("other{SCOPE_KEY_SEPARATOR}repository");
    let invalid = vec![9, b'{', b'}'];
    insert_configuration(&mut connection, &invalid_key, &invalid);
    assert!(connection.run_next_migration(MIGRATIONS).is_err());
    assert_eq!(stored_configuration(&mut connection, &key), valid);
    assert_eq!(stored_configuration(&mut connection, &invalid_key), invalid);
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions.len(), migration_number(PREVIOUS_MIGRATION_VERSION));
    assert_eq!(versions.last().map(String::as_str), Some(PREVIOUS_MIGRATION_VERSION));
    let tables = user_table_names(&mut connection);
    assert!(tables.len() >= ADDED_TABLES.len());
    for table in ADDED_TABLES {
        assert!(tables.iter().all(|name| name != table));
    }
}

#[test]
fn exact_tool_replay_is_idempotent_and_altered_digest_is_rejected() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let run = run_record();
    AgentRunRepository::insert(&mut connection, &run).expect("run inserted");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let runtime = runtime();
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
    let mut reopened = open_migrated(&sql_database_path(directory.path())).expect("reopen");
    let count = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_tool_calls")
        .get_result::<CountRow>(&mut reopened)
        .expect("tool call count")
        .count;
    assert_eq!(count, EXPECTED_SINGLE_ROW);
    let provenance_count = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_run_provenance")
        .get_result::<CountRow>(&mut reopened)
        .expect("provenance count")
        .count;
    assert_eq!(provenance_count, EXPECTED_SINGLE_ROW);
}

#[test]
fn denied_tool_call_is_audited_without_raw_payload_or_secret() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let run = run_record();
    AgentRunRepository::insert(&mut connection, &run).expect("run inserted");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store opened");
    let digest = format!("{:x}", Sha256::digest(SECRET_PAYLOAD.as_bytes()));
    let record = call_record(json!({ "denied": { "source": "repositoryPolicy" } }), &digest);
    runtime().block_on(append_tool_call(&store, &record)).expect("denial appended");
    drop(store);
    let mut connection = open_migrated(&sql_database_path(directory.path())).expect("reopen");
    let row = diesel::sql_query("SELECT record_json FROM agent_tool_calls")
        .get_result::<TextRow>(&mut connection)
        .expect("audited denial");
    let stored: ToolCallRecord = serde_json::from_str(&row.record_json).expect("valid audit row");
    assert_eq!(stored, record);
    assert!(!row.record_json.contains(SECRET_PAYLOAD));
    assert!(!row.record_json.contains("arguments"));
    assert!(!row.record_json.contains("resultPayload"));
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
    drop(store);
    let mut connection = open_migrated(&sql_database_path(directory.path())).expect("reopen");
    let count = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM mcp_server_activations \
         WHERE repository_identity = ? AND server_id = ? AND definition_digest = ? AND active = 1",
    )
    .bind::<Text, _>(REPOSITORY_IDENTITY)
    .bind::<Text, _>(SERVER)
    .bind::<Text, _>(DIGEST)
    .get_result::<CountRow>(&mut connection)
    .expect("activation count")
    .count;
    assert_eq!(count, EXPECTED_SINGLE_ROW);
}

#[test]
fn activated_servers_and_repository_configuration_are_loaded_for_admission() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    insert_configuration(&mut connection, &configuration_key(), &schema_two_configuration(true));
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store opened");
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
