use std::collections::BTreeMap;

use serde_json::{Map, Value};
use shared_errors::{Error, FlowRejection};
use shared_types::flow::{FlowNodeRun, FlowNodeRunRole};

use super::{
    keyspace::{split_record, stored_record},
    registry::FLOW_EXECUTIONS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::{store_err, store_failure};
use crate::sql::flow_executions::MAX_EXECUTION_JSON_BYTES;

const LEGACY_RUN_IDS: &str = "agentRunIds";
const LEGACY_PULL_REQUEST_IDS: &str = "localPullRequestIds";
const RUNS: &str = "runs";
const NODES: &str = "nodes";
const NODE_ID: &str = "nodeId";
const DEFINITION: &str = "definition";
const ID: &str = "id";
const TYPE: &str = "type";
const KIND_PLAN: &str = "agents.plan";
const KIND_RUN: &str = "agents.run";
const KIND_REVIEW: &str = "agents.review";

pub(super) fn record_flow_node_runs(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &FLOW_EXECUTIONS, upgraded_record)
}

fn malformed(detail: &'static str) -> Error {
    store_failure("migrate", FLOW_EXECUTIONS.name(), detail)
}

fn role_of(kind: &str) -> Option<FlowNodeRunRole> {
    match kind {
        KIND_PLAN => Some(FlowNodeRunRole::Planner),
        KIND_RUN => Some(FlowNodeRunRole::Author),
        KIND_REVIEW => Some(FlowNodeRunRole::Reviewer),
        _ => None,
    }
}

fn node_kinds(execution: &Value) -> Result<BTreeMap<String, String>, Error> {
    execution
        .get(DEFINITION)
        .and_then(|definition| definition.get(NODES))
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("definition nodes missing"))?
        .iter()
        .map(|node| {
            let id = node
                .get(ID)
                .and_then(Value::as_str)
                .ok_or_else(|| malformed("definition node id missing"))?;
            let kind = node
                .get(TYPE)
                .and_then(Value::as_str)
                .ok_or_else(|| malformed("definition node type missing"))?;
            Ok((id.to_owned(), kind.to_owned()))
        })
        .collect()
}

fn string_list(value: Option<Value>) -> Result<Vec<String>, Error> {
    let value = value.ok_or_else(|| malformed("legacy run list missing"))?;
    serde_json::from_value(value).map_err(|_| malformed("legacy run list malformed"))
}

fn upgrade_node(
    fields: &mut Map<String, Value>,
    kinds: &BTreeMap<String, String>,
) -> Result<(), Error> {
    let run_ids = string_list(fields.remove(LEGACY_RUN_IDS))?;
    let pull_request_ids = string_list(fields.remove(LEGACY_PULL_REQUEST_IDS))?;
    let node_id =
        fields.get(NODE_ID).and_then(Value::as_str).ok_or_else(|| malformed("node id missing"))?;
    let kind = kinds.get(node_id).ok_or_else(|| malformed("node absent from definition"))?;
    let runs: Vec<FlowNodeRun> = match role_of(kind) {
        Some(FlowNodeRunRole::Author) if pull_request_ids.len() <= run_ids.len() => run_ids
            .into_iter()
            .enumerate()
            .map(|(index, run_id)| FlowNodeRun {
                run_id,
                role: FlowNodeRunRole::Author,
                local_pull_request_id: pull_request_ids.get(index).cloned(),
            })
            .collect(),
        Some(role @ (FlowNodeRunRole::Planner | FlowNodeRunRole::Reviewer))
            if pull_request_ids.is_empty() =>
        {
            run_ids.into_iter().map(|run_id| FlowNodeRun::new(run_id, role)).collect()
        }
        None if run_ids.is_empty() && pull_request_ids.is_empty() => Vec::new(),
        _ => return Err(malformed("legacy run and pull request lists do not pair")),
    };
    let encoded =
        serde_json::to_value(runs).map_err(store_err("encode", FLOW_EXECUTIONS.name()))?;
    fields.insert(RUNS.to_owned(), encoded);
    Ok(())
}

fn upgraded_execution(json: &str) -> Result<String, Error> {
    let mut execution: Value =
        serde_json::from_str(json).map_err(|_| malformed("execution json malformed"))?;
    let kinds = node_kinds(&execution)?;
    let nodes = execution
        .get_mut(NODES)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| malformed("execution nodes missing"))?;
    for node in nodes {
        let fields = node.as_object_mut().ok_or_else(|| malformed("execution node malformed"))?;
        upgrade_node(fields, &kinds)?;
    }
    let upgraded =
        serde_json::to_string(&execution).map_err(store_err("encode", FLOW_EXECUTIONS.name()))?;
    if upgraded.len() > MAX_EXECUTION_JSON_BYTES {
        return Err(Error::Flow { reason: FlowRejection::Size });
    }
    Ok(upgraded)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, _) = split_record(stored, FLOW_EXECUTIONS.name())?;
    let mut record = FLOW_EXECUTIONS.decode_record(stored)?;
    record.value.execution_json = upgraded_execution(&record.value.execution_json)?;
    Ok(stored_record(version, &FLOW_EXECUTIONS.encode_value(&record.value)?))
}
