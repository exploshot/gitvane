use redb::ReadableTable;
use serde::Deserialize;
use shared_errors::Error;
use shared_types::flow::{FlowNodeRun, FlowNodeRunRole};

use super::{
    keyspace::{RecordKey, stored_record},
    registry::{AGENT_RUN_DELIVERIES, AGENT_RUNS, FLOW_EXECUTIONS},
    repository_settings_migration::drop_sandbox_setting,
    table::{EngineTable, typed_record},
};
use crate::{agent_records::StoredAgentRunDelivery, error::store_err};

#[derive(Deserialize)]
struct RecordedExecution {
    nodes: Vec<RecordedNode>,
}

#[derive(Deserialize)]
struct RecordedNode {
    runs: Vec<FlowNodeRun>,
}

pub(super) fn upgrade_agent_records(table: &mut EngineTable<'_>) -> Result<(), Error> {
    drop_sandbox_setting(table)?;
    for (run_id, local_pull_request_id) in delivered_flow_runs(table)? {
        let Some(run) = typed_record(&*table, &AGENT_RUNS, &RecordKey::new().text(&run_id))? else {
            continue;
        };
        let delivery = StoredAgentRunDelivery {
            run_id,
            repository_id: run.value.repository_id,
            local_pull_request_id,
            delivered_at_ms: run.value.updated_at_ms,
            commits: None,
            local_merge: None,
            pull_request: None,
        };
        let key = RecordKey::new().text(&delivery.repository_id).text(&delivery.run_id);
        let value = AGENT_RUN_DELIVERIES.encode_value(&delivery)?;
        table
            .insert(
                AGENT_RUN_DELIVERIES.physical_key(&key).as_slice(),
                stored_record(run.version, &value).as_slice(),
            )
            .map_err(store_err("insert", AGENT_RUN_DELIVERIES.name()))?;
    }
    Ok(())
}

fn delivered_flow_runs(table: &EngineTable<'_>) -> Result<Vec<(String, String)>, Error> {
    let prefix = FLOW_EXECUTIONS.prefix().bytes;
    let mut delivered = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", FLOW_EXECUTIONS.name()))? {
        let (key, stored) = entry.map_err(store_err("iter", FLOW_EXECUTIONS.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        let record = FLOW_EXECUTIONS.decode_record(stored.value())?;
        let execution: RecordedExecution = serde_json::from_str(&record.value.execution_json)
            .map_err(store_err("decode", FLOW_EXECUTIONS.name()))?;
        let runs = execution.nodes.into_iter().flat_map(|node| node.runs);
        delivered.extend(
            runs.filter(|run| run.role == FlowNodeRunRole::Author)
                .filter_map(|run| Some((run.run_id, run.local_pull_request_id?))),
        );
    }
    Ok(delivered)
}
