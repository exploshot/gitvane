use serde::{Deserialize, Serialize};
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowNodeRun, FlowNodeRunRole, FlowVersion,
};

use crate::engine::{
    FLOW_EXECUTION_RUNS, FLOW_EXECUTIONS, FLOW_EXECUTIONS_BY_FLOW, FLOW_EXECUTIONS_BY_MULTIPLAN_PR,
    FLOW_RUNNING_EXECUTIONS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::flows::{load_flow, stage_remote_flow_version};
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub const MAX_EXECUTION_JSON_BYTES: usize = 1_000_000;
pub const FLOW_EXECUTION_PAGE_SIZE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFlowExecution {
    id: String,
    flow_id: String,
    created_at_ms: i64,
    revision: u64,
    pub(crate) execution_json: String,
}

pub(crate) struct LoadedExecution {
    pub(crate) execution: FlowExecution,
    pub(crate) version: RecordVersion,
}

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn execution_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn by_flow_key(flow_id: &str, id: &str) -> RecordKey {
    RecordKey::new().text(flow_id).text(id)
}

fn by_multiplan_key(multiplan_id: &str, pr_id: &str, id: &str) -> RecordKey {
    RecordKey::new().text(multiplan_id).text(pr_id).text(id)
}

fn execution_json(execution: &FlowExecution) -> Result<String> {
    let json = serde_json::to_string(execution).map_err(|_| rejected(FlowRejection::Size))?;
    if json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    Ok(json)
}

fn stored_of(execution: &FlowExecution) -> Result<StoredFlowExecution> {
    Ok(StoredFlowExecution {
        id: execution.id.clone(),
        flow_id: execution.flow_id.clone(),
        created_at_ms: execution.created_at_ms,
        revision: execution.revision,
        execution_json: execution_json(execution)?,
    })
}

fn decode_execution(stored: &StoredFlowExecution) -> Result<FlowExecution> {
    if stored.execution_json.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(rejected(FlowRejection::Size));
    }
    let execution: FlowExecution =
        serde_json::from_str(&stored.execution_json).map_err(|_| rejected(FlowRejection::Yaml))?;
    if execution.id != stored.id
        || execution.flow_id != stored.flow_id
        || execution.created_at_ms != stored.created_at_ms
        || execution.revision != stored.revision
    {
        return Err(rejected(FlowRejection::Identity));
    }
    Ok(execution)
}

fn release_extends(
    before: Option<&shared_types::release_flow::ReleaseRun>,
    after: Option<&shared_types::release_flow::ReleaseRun>,
) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(before), Some(after)) => {
            before.tag_name == after.tag_name
                && after.approvals.starts_with(&before.approvals)
                && after.results.starts_with(&before.results)
        }
        _ => false,
    }
}

fn runs_extend(before: &[FlowNodeRun], after: &[FlowNodeRun]) -> bool {
    after.len() >= before.len()
        && before.iter().zip(after).all(|(prior, next)| {
            prior.run_id == next.run_id
                && prior.role == next.role
                && (prior.local_pull_request_id == next.local_pull_request_id
                    || (prior.local_pull_request_id.is_none()
                        && prior.role == FlowNodeRunRole::Author))
        })
}

fn newest_first(entries: &mut [(i64, String)]) {
    entries.sort_by(|left, right| right.cmp(left));
}

pub(crate) fn load_execution(snapshot: &Snapshot, id: &str) -> Result<LoadedExecution> {
    let record = snapshot
        .get(&FLOW_EXECUTIONS, &execution_key(id))?
        .ok_or_else(|| rejected(FlowRejection::ExecutionNotFound))?;
    Ok(LoadedExecution { execution: decode_execution(&record.value)?, version: record.version })
}

fn load_executions(snapshot: &Snapshot, entries: &[(i64, String)]) -> Result<Vec<FlowExecution>> {
    entries.iter().map(|(_, id)| Ok(load_execution(snapshot, id)?.execution)).collect()
}

fn index_entries(
    snapshot: &Snapshot,
    keyspace: &crate::engine::Keyspace<(i64, String)>,
    prefix: &RecordKey,
) -> Result<Vec<(i64, String)>> {
    let mut entries = snapshot.scan_values(keyspace, prefix)?;
    newest_first(&mut entries);
    Ok(entries)
}

pub(crate) fn multiplan_executions(
    snapshot: &Snapshot,
    multiplan_id: &str,
    pr_id: &str,
) -> Result<Vec<FlowExecution>> {
    let prefix = RecordKey::new().text(multiplan_id).text(pr_id);
    let entries = index_entries(snapshot, &FLOW_EXECUTIONS_BY_MULTIPLAN_PR, &prefix)?;
    load_executions(snapshot, &entries)
}

pub(crate) fn get_flow_execution(snapshot: &Snapshot, id: &str) -> Result<FlowExecution> {
    Ok(load_execution(snapshot, id)?.execution)
}

fn get_flow_execution_for_run(snapshot: &Snapshot, run_id: &str) -> Result<Option<FlowExecution>> {
    shared_types::agent_runtime::AgentRunId::try_from(run_id.to_owned())?;
    snapshot
        .get(&FLOW_EXECUTION_RUNS, &RecordKey::new().text(run_id))?
        .map(|record| get_flow_execution(snapshot, &record.value))
        .transpose()
}

fn list_flow_executions_page(
    snapshot: &Snapshot,
    flow_id: &str,
    offset: u64,
) -> Result<Vec<FlowExecution>> {
    let offset = usize::try_from(offset).map_err(|_| rejected(FlowRejection::Size))?;
    let entries =
        index_entries(snapshot, &FLOW_EXECUTIONS_BY_FLOW, &RecordKey::new().text(flow_id))?;
    let page: Vec<(i64, String)> =
        entries.into_iter().skip(offset).take(FLOW_EXECUTION_PAGE_SIZE).collect();
    load_executions(snapshot, &page)
}

fn list_flow_executions(snapshot: &Snapshot, flow_id: &str) -> Result<Vec<FlowExecution>> {
    let entries =
        index_entries(snapshot, &FLOW_EXECUTIONS_BY_FLOW, &RecordKey::new().text(flow_id))?;
    load_executions(snapshot, &entries)
}

fn list_running_flow_executions(snapshot: &Snapshot) -> Result<Vec<FlowExecution>> {
    let entries = index_entries(snapshot, &FLOW_RUNNING_EXECUTIONS, &RecordKey::new())?;
    load_executions(snapshot, &entries)
}

fn stage_indexes(writes: &mut WriteSet, execution: &FlowExecution) -> Result<()> {
    let entry = (execution.created_at_ms, execution.id.clone());
    writes.put(
        &FLOW_EXECUTIONS_BY_FLOW,
        &by_flow_key(&execution.flow_id, &execution.id),
        &entry,
    )?;
    if let Some(gate) = &execution.package.multiplan_approval {
        writes.put(
            &FLOW_EXECUTIONS_BY_MULTIPLAN_PR,
            &by_multiplan_key(&gate.multiplan_id, &gate.pr_id, &execution.id),
            &entry,
        )?;
    }
    let running_key = execution_key(&execution.id);
    if execution.state == FlowExecutionState::Running {
        writes.put(&FLOW_RUNNING_EXECUTIONS, &running_key, &entry)?;
    } else {
        writes.delete(&FLOW_RUNNING_EXECUTIONS, &running_key)?;
    }
    Ok(())
}

pub(crate) fn stage_create_execution(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    execution: &FlowExecution,
) -> Result<()> {
    let record = load_flow(snapshot, &execution.flow_id)?.record;
    if record.summary.archived {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    if !record.versions.iter().any(|version| {
        version.number == execution.version && version.definition == execution.definition
    }) {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    stage_new_execution(snapshot, writes, execution)
}

pub(crate) fn stage_new_execution(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    execution: &FlowExecution,
) -> Result<()> {
    if snapshot.version(&FLOW_EXECUTIONS, &execution_key(&execution.id))? != RecordVersion::ABSENT {
        return Err(rejected(FlowRejection::DuplicateId));
    }
    writes.put_if(
        &FLOW_EXECUTIONS,
        &execution_key(&execution.id),
        RecordVersion::ABSENT,
        &stored_of(execution)?,
    )?;
    stage_indexes(writes, execution)
}

pub(crate) fn stage_update_execution(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    execution: &FlowExecution,
    expected_revision: u64,
) -> Result<()> {
    let loaded = load_execution(snapshot, &execution.id)?;
    let prior = loaded.execution;
    if prior.flow_id != execution.flow_id
        || prior.created_at_ms != execution.created_at_ms
        || prior.version != execution.version
        || prior.definition != execution.definition
        || prior.package != execution.package
        || prior.multiplan_build_local_pr_id != execution.multiplan_build_local_pr_id
        || !release_extends(prior.release.as_deref(), execution.release.as_deref())
        || (!prior.plan.is_empty() && prior.plan != execution.plan)
        || prior.revision != expected_revision
        || execution.revision <= expected_revision
        || !execution.events.starts_with(&prior.events)
        || prior.nodes.len() != execution.nodes.len()
        || prior.nodes.iter().zip(&execution.nodes).any(|(before, after)| {
            before.node_id != after.node_id
                || !runs_extend(&before.runs, &after.runs)
                || !after.review_verdicts.starts_with(&before.review_verdicts)
                || !after.gate_results.starts_with(&before.gate_results)
        })
    {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    writes.put_if(
        &FLOW_EXECUTIONS,
        &execution_key(&execution.id),
        loaded.version,
        &stored_of(execution)?,
    )?;
    stage_indexes(writes, execution)?;
    for (before, after) in prior.nodes.iter().zip(&execution.nodes) {
        for run in &after.runs[before.runs.len()..] {
            shared_types::agent_runtime::AgentRunId::try_from(run.run_id.clone())?;
            let key = RecordKey::new().text(&run.run_id);
            if snapshot.version(&FLOW_EXECUTION_RUNS, &key)? != RecordVersion::ABSENT {
                return Err(rejected(FlowRejection::ExecutionChanged));
            }
            writes.put_if(&FLOW_EXECUTION_RUNS, &key, RecordVersion::ABSENT, &execution.id)?;
        }
    }
    Ok(())
}

impl SqlStore {
    pub async fn admit_flow_execution(
        &self,
        execution: FlowExecution,
        synchronize: bool,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution, &synchronize))?, move || {
            durable.update(|snapshot, writes| {
                if synchronize {
                    let version = FlowVersion {
                        number: execution.version,
                        definition: execution.definition.clone(),
                    };
                    stage_remote_flow_version(snapshot, writes, &version, validate)?;
                    stage_new_execution(snapshot, writes, &execution)?;
                } else {
                    stage_create_execution(snapshot, writes, &execution)?;
                }
                Ok(execution.clone())
            })
        })
        .await
    }

    pub async fn admit_carried_flow_execution(
        &self,
        execution: FlowExecution,
        validate: fn(&FlowDefinition) -> Result<()>,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&execution)?, move || {
            durable.update(|snapshot, writes| {
                validate(&execution.definition)?;
                if load_flow(snapshot, &execution.flow_id)?.record.summary.archived {
                    return Err(rejected(FlowRejection::Checkpoint));
                }
                stage_new_execution(snapshot, writes, &execution)?;
                Ok(execution.clone())
            })
        })
        .await
    }

    pub async fn get_flow_execution(&self, id: String) -> Result<FlowExecution> {
        self.read_snapshot(move |snapshot| get_flow_execution(snapshot, &id)).await
    }

    pub async fn get_flow_execution_for_run(
        &self,
        run_id: String,
    ) -> Result<Option<FlowExecution>> {
        self.read_snapshot(move |snapshot| get_flow_execution_for_run(snapshot, &run_id)).await
    }

    pub async fn list_flow_executions(&self, flow_id: String) -> Result<Vec<FlowExecution>> {
        self.read_snapshot(move |snapshot| list_flow_executions(snapshot, &flow_id)).await
    }

    pub async fn list_flow_executions_page(
        &self,
        flow_id: String,
        offset: u64,
    ) -> Result<Vec<FlowExecution>> {
        self.read_snapshot(move |snapshot| list_flow_executions_page(snapshot, &flow_id, offset))
            .await
    }

    pub async fn list_running_flow_executions(&self) -> Result<Vec<FlowExecution>> {
        self.read_snapshot(list_running_flow_executions).await
    }

    pub async fn update_flow_execution(
        &self,
        execution: FlowExecution,
        expected_revision: u64,
    ) -> Result<FlowExecution> {
        let durable = self.durable_handle();
        self.write(payload_bytes_of(&(&execution, &expected_revision))?, move || {
            durable.update(|snapshot, writes| {
                stage_update_execution(snapshot, writes, &execution, expected_revision)?;
                Ok(execution.clone())
            })
        })
        .await
    }
}
