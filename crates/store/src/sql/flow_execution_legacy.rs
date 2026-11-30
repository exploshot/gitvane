use serde_json::{Map, Value};
use shared_errors::{FlowRejection, Result};
use shared_types::flow::{FlowNodeRun, FlowNodeRunRole};
use std::collections::BTreeMap;

use crate::sql::flow_executions::rejected;

const LEGACY_RUN_IDS: &str = "agentRunIds";
const LEGACY_PULL_REQUEST_IDS: &str = "localPullRequestIds";
const RUNS: &str = "runs";
const NODES: &str = "nodes";
const NODE_ID: &str = "nodeId";
const DEFINITION: &str = "definition";
const ID: &str = "id";
const KIND: &str = "kind";
const KIND_PLAN: &str = "agents.plan";
const KIND_RUN: &str = "agents.run";
const KIND_REVIEW: &str = "agents.review";

fn malformed() -> shared_errors::Error {
    rejected(FlowRejection::Yaml)
}

fn role_of(kind: &str) -> Option<FlowNodeRunRole> {
    match kind {
        KIND_PLAN => Some(FlowNodeRunRole::Planner),
        KIND_RUN => Some(FlowNodeRunRole::Author),
        KIND_REVIEW => Some(FlowNodeRunRole::Reviewer),
        _ => None,
    }
}

fn node_kinds(execution: &Value) -> Result<BTreeMap<String, String>> {
    execution
        .get(DEFINITION)
        .and_then(|definition| definition.get(NODES))
        .and_then(Value::as_array)
        .ok_or_else(malformed)?
        .iter()
        .map(|node| {
            let id = node.get(ID).and_then(Value::as_str).ok_or_else(malformed)?;
            let kind = node.get(KIND).and_then(Value::as_str).ok_or_else(malformed)?;
            Ok((id.to_owned(), kind.to_owned()))
        })
        .collect()
}

fn string_list(value: Option<Value>) -> Result<Vec<String>> {
    serde_json::from_value(value.ok_or_else(malformed)?).map_err(|_| malformed())
}

fn upgrade_node(fields: &mut Map<String, Value>, kinds: &BTreeMap<String, String>) -> Result<()> {
    let run_ids = string_list(fields.remove(LEGACY_RUN_IDS))?;
    let pull_request_ids = string_list(fields.remove(LEGACY_PULL_REQUEST_IDS))?;
    let node_id = fields.get(NODE_ID).and_then(Value::as_str).ok_or_else(malformed)?;
    let kind = kinds.get(node_id).ok_or_else(malformed)?;
    let runs = match role_of(kind) {
        Some(role) if pull_request_ids.len() <= run_ids.len() => run_ids
            .into_iter()
            .enumerate()
            .map(|(index, run_id)| FlowNodeRun {
                run_id,
                role,
                local_pull_request_id: pull_request_ids.get(index).cloned(),
            })
            .collect::<Vec<_>>(),
        None if run_ids.is_empty() && pull_request_ids.is_empty() => Vec::new(),
        _ => return Err(malformed()),
    };
    fields.insert(RUNS.to_owned(), serde_json::to_value(runs).map_err(|_| malformed())?);
    Ok(())
}

pub(crate) fn upgrade(execution: &mut Value) -> Result<()> {
    let kinds = node_kinds(execution)?;
    let nodes = execution.get_mut(NODES).and_then(Value::as_array_mut).ok_or_else(malformed)?;
    for node in nodes {
        let fields = node.as_object_mut().ok_or_else(malformed)?;
        if fields.contains_key(LEGACY_RUN_IDS) {
            upgrade_node(fields, &kinds)?;
        }
    }
    Ok(())
}
