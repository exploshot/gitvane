use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, McpServerActivation, ToolApproval, ToolApprovalScope,
};
use shared_types::repository_configuration::MAX_MCP_SERVERS;

use crate::engine::{
    AGENT_RUNS, MCP_APPROVAL_BOUNDARIES, MCP_APPROVAL_POLICY_DIGESTS, MCP_APPROVAL_SCOPE,
    MCP_SERVER_ACTIVATIONS, MCP_TOOL_APPROVALS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::error::{current_unix_seconds, store_failure};
use crate::sql::agent_runs::{is_terminal_state, run_key, run_state_of};
use crate::sql::{SqlStore, payload_bytes_of};

const MATCH_OPERATION: &str = "mcp_tool_approval_match";
const LIST_OPERATION: &str = "mcp_server_activation_list";
const APPROVAL_LIST_OPERATION: &str = "mcp_tool_approval_list";
const APPROVALS_SUBJECT: &str = "mcp_tool_approvals";
const ACTIVATIONS_SUBJECT: &str = "mcp_server_activations";
const APPROVAL_SCOPE_MISMATCH: &str = "tool approval scope does not match the configured scope";
const CORRUPT_RECORD: &str = "agent tooling record is corrupt";
const EMPTY_SCOPE_KEY: &str = "";
const NO_APPROVAL_BOUNDARY: u64 = 0;

pub type ToolApprovalEntry = (String, ToolApproval, Option<i64>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToolApproval {
    origin_repository_identity: String,
    configuration_digest: String,
    tool: String,
    saved_at_seconds: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMcpServerActivation {
    repository_identity: String,
    server_id: String,
    definition_digest: String,
    active: bool,
    updated_at_ms: i64,
}

fn scope_name(scope: ToolApprovalScope) -> &'static str {
    match scope {
        ToolApprovalScope::PerRun => "per_run",
        ToolApprovalScope::PerRepository => "per_repository",
        ToolApprovalScope::Global => "global",
    }
}

fn stale() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::StaleGrant }
}

fn singleton_key() -> RecordKey {
    RecordKey::new()
}

fn repository_key(repository_identity: &str) -> RecordKey {
    RecordKey::new().text(repository_identity)
}

fn activation_key(repository_identity: &str, server_id: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(server_id)
}

fn approval_prefix(
    scope: ToolApprovalScope,
    run_key: &str,
    repository_key: &str,
    configuration_digest: &str,
) -> RecordKey {
    RecordKey::new()
        .text(scope_name(scope))
        .text(run_key)
        .text(repository_key)
        .text(configuration_digest)
}

fn approval_scope_keys(approval: &ToolApproval) -> (String, String) {
    let run_key = match approval.run_id() {
        Some(run_id) => run_id.to_hex(),
        None => EMPTY_SCOPE_KEY.to_owned(),
    };
    let repository_key = match approval.repository_identity() {
        Some(identity) => identity.to_owned(),
        None => EMPTY_SCOPE_KEY.to_owned(),
    };
    (run_key, repository_key)
}

fn permission_prefix(approval: &ToolApproval) -> RecordKey {
    let (run_key, repository_key) = approval_scope_keys(approval);
    approval_prefix(approval.scope(), &run_key, &repository_key, approval.configuration_digest())
        .text(approval.tool().wire_name())
}

fn validated_approval(approval: &ToolApproval) -> Result<()> {
    ToolApproval::new(
        approval.scope(),
        approval.run_id(),
        approval.repository_identity().map(str::to_owned),
        approval.configuration_digest().to_owned(),
        approval.tool(),
    )?;
    Ok(())
}

fn read_scope(snapshot: &Snapshot) -> Result<(ToolApprovalScope, RecordVersion)> {
    match snapshot.get(&MCP_APPROVAL_SCOPE, &singleton_key())? {
        Some(record) => Ok((record.value, record.version)),
        None => Ok((ToolApprovalScope::default(), RecordVersion::ABSENT)),
    }
}

fn read_digest(
    snapshot: &Snapshot,
    repository_identity: &str,
) -> Result<Option<(String, RecordVersion)>> {
    Ok(snapshot
        .get(&MCP_APPROVAL_POLICY_DIGESTS, &repository_key(repository_identity))?
        .map(|record| (record.value, record.version)))
}

fn stage_invalidation(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    repository_identity: &str,
) -> Result<()> {
    let latest = snapshot
        .scan_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())?
        .into_iter()
        .map(|(_, record)| record.version.get())
        .max();
    let Some(latest) = latest else {
        return Ok(());
    };
    let key = repository_key(repository_identity);
    let boundary = match snapshot.get(&MCP_APPROVAL_BOUNDARIES, &key)? {
        Some(previous) => (previous.value.max(latest), previous.version),
        None => (latest, RecordVersion::ABSENT),
    };
    writes.put_if(&MCP_APPROVAL_BOUNDARIES, &key, boundary.1, &boundary.0)
}

fn stage_origin_deletions(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    origin_repository_identity: &str,
    keep_digest: Option<&str>,
) -> Result<()> {
    for (key, record) in snapshot.scan_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())? {
        let stored = &record.value;
        if stored.origin_repository_identity == origin_repository_identity
            && keep_digest != Some(stored.configuration_digest.as_str())
        {
            writes.delete_if(&MCP_TOOL_APPROVALS, &key, record.version)?;
        }
    }
    Ok(())
}

fn stage_policy_digest(
    snapshot: &Snapshot,
    repository_identity: &str,
    digest: &str,
) -> Result<WriteSet> {
    ToolApproval::validate_lookup(repository_identity, digest)?;
    let mut writes = WriteSet::new();
    let version = match read_digest(snapshot, repository_identity)? {
        Some((active, version)) => {
            if active != digest {
                stage_invalidation(snapshot, &mut writes, repository_identity)?;
            }
            version
        }
        None => RecordVersion::ABSENT,
    };
    writes.put_if(
        &MCP_APPROVAL_POLICY_DIGESTS,
        &repository_key(repository_identity),
        version,
        &digest.to_owned(),
    )?;
    stage_origin_deletions(snapshot, &mut writes, repository_identity, Some(digest))?;
    Ok(writes)
}

fn stage_scope(snapshot: &Snapshot, scope: ToolApprovalScope) -> Result<WriteSet> {
    let mut writes = WriteSet::new();
    let (current, version) = read_scope(snapshot)?;
    if current == scope {
        return Ok(writes);
    }
    writes.delete_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())?;
    writes.put_if(&MCP_APPROVAL_SCOPE, &singleton_key(), version, &scope)?;
    Ok(writes)
}

fn stage_approval(
    snapshot: &Snapshot,
    repository_identity: &str,
    approval: &ToolApproval,
) -> Result<WriteSet> {
    validated_approval(approval)?;
    ToolApproval::validate_lookup(repository_identity, approval.configuration_digest())?;
    let (scope, scope_version) = read_scope(snapshot)?;
    if scope != approval.scope() {
        return Err(Error::Validation { reason: APPROVAL_SCOPE_MISMATCH.to_owned() });
    }
    let active = read_digest(snapshot, repository_identity)?;
    let (digest, digest_version) = match active {
        Some((digest, version))
            if digest == approval.configuration_digest()
                && approval
                    .repository_identity()
                    .is_none_or(|identity| identity == repository_identity) =>
        {
            (digest, version)
        }
        Some(_) | None => return Err(stale()),
    };
    if let Some(run_id) = approval.run_id()
        && let Some(run) = snapshot.get(&AGENT_RUNS, &run_key(&run_id.to_hex()))?
        && is_terminal_state(run_state_of(&run.value)?)
    {
        return Err(stale());
    }
    let mut writes = WriteSet::new();
    let key = permission_prefix(approval).text(repository_identity);
    if snapshot.version(&MCP_TOOL_APPROVALS, &key)? != RecordVersion::ABSENT {
        return Ok(writes);
    }
    writes.put_if(&MCP_APPROVAL_SCOPE, &singleton_key(), scope_version, &scope)?;
    writes.put_if(
        &MCP_APPROVAL_POLICY_DIGESTS,
        &repository_key(repository_identity),
        digest_version,
        &digest,
    )?;
    let stored = StoredToolApproval {
        origin_repository_identity: repository_identity.to_owned(),
        configuration_digest: digest,
        tool: approval.tool().wire_name().to_owned(),
        saved_at_seconds: Some(current_unix_seconds(APPROVALS_SUBJECT)?),
    };
    writes.put_if(&MCP_TOOL_APPROVALS, &key, RecordVersion::ABSENT, &stored)?;
    Ok(writes)
}

fn stage_revocations(snapshot: &Snapshot, approvals: &[ToolApproval]) -> Result<(WriteSet, usize)> {
    let mut writes = WriteSet::new();
    let mut revoked = 0;
    for approval in approvals {
        validated_approval(approval)?;
        let saved = permission_prefix(approval);
        revoked += snapshot.keys_in_prefix(&MCP_TOOL_APPROVALS, &saved)?.len();
        writes.delete_prefix(&MCP_TOOL_APPROVALS, &saved)?;
    }
    Ok((writes, revoked))
}

fn stage_clear(snapshot: &Snapshot) -> Result<(WriteSet, usize)> {
    let revoked = snapshot.keys_in_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())?.len();
    let mut writes = WriteSet::new();
    writes.delete_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())?;
    Ok((writes, revoked))
}

pub(crate) fn stage_ended_run(writes: &mut WriteSet, run_id: AgentRunId) -> Result<()> {
    let of_run =
        RecordKey::new().text(scope_name(ToolApprovalScope::PerRun)).text(&run_id.to_hex());
    writes.delete_prefix(&MCP_TOOL_APPROVALS, &of_run)
}

fn stage_activation(snapshot: &Snapshot, activation: &McpServerActivation) -> Result<WriteSet> {
    let repository_identity = activation.repository_identity();
    let key = activation_key(repository_identity, activation.server_id());
    let prior = snapshot.get(&MCP_SERVER_ACTIVATIONS, &key)?;
    let digest = read_digest(snapshot, repository_identity)?;
    let changed_definition = prior
        .as_ref()
        .map(|record| record.value.definition_digest.as_str())
        .or(digest.as_ref().map(|(active, _)| active.as_str()))
        .is_some_and(|known| known != activation.definition_digest());
    let mut writes = WriteSet::new();
    if changed_definition {
        stage_invalidation(snapshot, &mut writes, repository_identity)?;
        stage_origin_deletions(snapshot, &mut writes, repository_identity, None)?;
        if let Some((_, version)) = digest {
            writes.delete_if(
                &MCP_APPROVAL_POLICY_DIGESTS,
                &repository_key(repository_identity),
                version,
            )?;
        }
    }
    let version = match &prior {
        Some(record) => record.version,
        None => RecordVersion::ABSENT,
    };
    let stored = StoredMcpServerActivation {
        repository_identity: repository_identity.to_owned(),
        server_id: activation.server_id().to_owned(),
        definition_digest: activation.definition_digest().to_owned(),
        active: activation.active(),
        updated_at_ms: activation.updated_at_ms(),
    };
    writes.put_if(&MCP_SERVER_ACTIVATIONS, &key, version, &stored)?;
    Ok(writes)
}

fn matching(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    repository_identity: &str,
    configuration_digest: &str,
) -> Result<Vec<GitVaneTool>> {
    ToolApproval::validate_lookup(repository_identity, configuration_digest)?;
    match read_digest(snapshot, repository_identity)? {
        Some((active, _)) if active == configuration_digest => {}
        Some(_) | None => return Ok(Vec::new()),
    }
    let activations = list_activations(snapshot, repository_identity)?;
    if !activations.is_empty() && !activations.iter().any(McpServerActivation::active) {
        return Ok(Vec::new());
    }
    let (scope, _) = read_scope(snapshot)?;
    let boundary =
        match snapshot.get(&MCP_APPROVAL_BOUNDARIES, &repository_key(repository_identity))? {
            Some(record) => record.value,
            None => NO_APPROVAL_BOUNDARY,
        };
    let (run_key, scope_repository) = match scope {
        ToolApprovalScope::Global => (EMPTY_SCOPE_KEY.to_owned(), EMPTY_SCOPE_KEY),
        ToolApprovalScope::PerRepository => (EMPTY_SCOPE_KEY.to_owned(), repository_identity),
        ToolApprovalScope::PerRun => (run_id.to_hex(), repository_identity),
    };
    let prefix = approval_prefix(scope, &run_key, scope_repository, configuration_digest);
    let names: BTreeSet<String> = snapshot
        .scan_prefix(&MCP_TOOL_APPROVALS, &prefix)?
        .into_iter()
        .filter(|(_, record)| record.version.get() > boundary)
        .map(|(_, record)| record.value.tool)
        .collect();
    if names.len() > GitVaneTool::ALL.len() {
        return Err(store_failure(
            MATCH_OPERATION,
            APPROVALS_SUBJECT,
            &format!("list exceeds {} records", GitVaneTool::ALL.len()),
        ));
    }
    names
        .iter()
        .map(|name| {
            GitVaneTool::from_wire_name(name)
                .ok_or_else(|| store_failure(MATCH_OPERATION, APPROVALS_SUBJECT, CORRUPT_RECORD))
        })
        .collect()
}

fn stored_scope(name: &str) -> Option<ToolApprovalScope> {
    [ToolApprovalScope::PerRun, ToolApprovalScope::PerRepository, ToolApprovalScope::Global]
        .into_iter()
        .find(|scope| scope_name(*scope) == name)
}

fn decode_approval(
    key: &RecordKey,
    stored: StoredToolApproval,
) -> Result<Option<ToolApprovalEntry>> {
    let texts = key.texts()?;
    let [scope, run, repository, ..] = texts.as_slice() else {
        return Ok(None);
    };
    let (Some(scope), Some(tool)) =
        (stored_scope(scope), GitVaneTool::from_wire_name(&stored.tool))
    else {
        return Ok(None);
    };
    let run_id = (run != EMPTY_SCOPE_KEY).then(|| AgentRunId::try_from(run.clone())).transpose()?;
    let repository = (repository != EMPTY_SCOPE_KEY).then(|| repository.clone());
    let approval = ToolApproval::new(scope, run_id, repository, stored.configuration_digest, tool)?;
    Ok(Some((stored.origin_repository_identity, approval, stored.saved_at_seconds)))
}

fn list_approvals(snapshot: &Snapshot) -> Result<Vec<ToolApprovalEntry>> {
    snapshot
        .scan_prefix(&MCP_TOOL_APPROVALS, &RecordKey::new())?
        .into_iter()
        .map(|(key, record)| {
            decode_approval(&key, record.value)?.ok_or_else(|| {
                store_failure(APPROVAL_LIST_OPERATION, APPROVALS_SUBJECT, CORRUPT_RECORD)
            })
        })
        .collect()
}

fn list_activations(
    snapshot: &Snapshot,
    repository_identity: &str,
) -> Result<Vec<McpServerActivation>> {
    let rows =
        snapshot.scan_prefix(&MCP_SERVER_ACTIVATIONS, &repository_key(repository_identity))?;
    if rows.len() > MAX_MCP_SERVERS {
        return Err(Error::AgentTooling { reason: AgentToolingRejection::LimitExceeded });
    }
    rows.into_iter()
        .map(|(_, record)| {
            let stored = record.value;
            McpServerActivation::new(
                stored.repository_identity,
                stored.server_id,
                stored.definition_digest,
                stored.active,
                stored.updated_at_ms,
            )
            .map_err(|_| store_failure(LIST_OPERATION, ACTIVATIONS_SUBJECT, CORRUPT_RECORD))
        })
        .collect()
}

pub async fn list_server_activations(
    store: &SqlStore,
    repository_identity: &str,
) -> Result<Vec<McpServerActivation>> {
    let repository_identity = repository_identity.to_owned();
    store.read_snapshot(move |snapshot| list_activations(snapshot, &repository_identity)).await
}

pub async fn set_server_activation(
    store: &SqlStore,
    activation: &McpServerActivation,
) -> Result<()> {
    let activation = activation.clone();
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&activation)?, move || {
            durable.commit_optimistic(|snapshot| Ok((stage_activation(snapshot, &activation)?, ())))
        })
        .await
}

pub async fn get_tool_approval_scope(store: &SqlStore) -> Result<ToolApprovalScope> {
    store.read_snapshot(move |snapshot| Ok(read_scope(snapshot)?.0)).await
}

pub async fn set_tool_approval_scope(store: &SqlStore, scope: ToolApprovalScope) -> Result<()> {
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&scope)?, move || {
            durable.commit_optimistic(|snapshot| Ok((stage_scope(snapshot, scope)?, ())))
        })
        .await
}

pub async fn set_tool_approval_policy_digest(
    store: &SqlStore,
    repository_identity: &str,
    digest: &str,
) -> Result<()> {
    let repository_identity = repository_identity.to_owned();
    let digest = digest.to_owned();
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&(&digest, &repository_identity))?, move || {
            durable.commit_optimistic(|snapshot| {
                Ok((stage_policy_digest(snapshot, &repository_identity, &digest)?, ()))
            })
        })
        .await
}

pub async fn put_tool_approval(
    store: &SqlStore,
    repository_identity: &str,
    approval: &ToolApproval,
) -> Result<()> {
    let repository_identity = repository_identity.to_owned();
    let approval = approval.clone();
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&(&approval, &repository_identity))?, move || {
            durable.commit_optimistic(|snapshot| {
                Ok((stage_approval(snapshot, &repository_identity, &approval)?, ()))
            })
        })
        .await
}

pub async fn list_tool_approvals(store: &SqlStore) -> Result<Vec<ToolApprovalEntry>> {
    store.read_snapshot(list_approvals).await
}

pub async fn revoke_tool_approvals(
    store: &SqlStore,
    approvals: Vec<ToolApproval>,
) -> Result<usize> {
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&approvals)?, move || {
            durable.commit_optimistic(|snapshot| stage_revocations(snapshot, &approvals))
        })
        .await
}

pub async fn clear_tool_approvals(store: &SqlStore) -> Result<usize> {
    let durable = store.durable_handle();
    store.write(payload_bytes_of(&())?, move || durable.commit_optimistic(stage_clear)).await
}

pub async fn matching_tool_approvals(
    store: &SqlStore,
    run_id: AgentRunId,
    repository_identity: &str,
    configuration_digest: &str,
) -> Result<Vec<GitVaneTool>> {
    let repository_identity = repository_identity.to_owned();
    let configuration_digest = configuration_digest.to_owned();
    store
        .read_snapshot(move |snapshot| {
            matching(snapshot, run_id, &repository_identity, &configuration_digest)
        })
        .await
}
