use std::collections::{BTreeMap, BTreeSet};

use crate::bounded_yaml::{YamlLimits, bounded_options};
use serde::Deserialize;
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::ci_runs::{
    CI_FALSE_VALUE, CI_INPUT_CHOICE_LIMIT, CI_INPUT_LIMIT, CI_INPUT_NAME_BYTES,
    CI_INPUT_VALUE_BYTES, CI_TRUE_VALUE, CiInput, CiInputKind, CiJob, CiJobPlan,
};

const MAX_WORKFLOW_BYTES: usize = 256 * 1024;
const MAX_YAML_DEPTH: usize = 32;
const MAX_YAML_EVENTS: usize = 32_768;
const MAX_YAML_NODES: usize = 16_384;
const MAX_YAML_ANCHORS: usize = 64;
const MAX_YAML_ALIASES: usize = 256;
const DOCUMENT_MARKER: &str = "---";
const DISPATCH_EVENT: &str = "workflow_dispatch";
const EXPRESSION_OPEN: &str = "${{";
const MATRIX_SEPARATOR: &str = " (";
const CALL_SEPARATOR: &str = " / ";
const TYPE_BOOLEAN: &str = "boolean";
const TYPE_CHOICE: &str = "choice";
const TYPE_NUMBER: &str = "number";
const TYPE_ARRAY: &str = "array";
const WORKFLOW_TOO_LARGE: &str = "workflow file is larger than the supported size";
const WORKFLOW_UNREADABLE: &str = "workflow file could not be read";
const INPUT_UNUSABLE: &str = "workflow file declares an input that cannot be used";
const TOO_MANY_INPUTS: &str = "workflow file declares too many inputs";
const UNKNOWN_INPUT: &str = "unknown start input";
const REQUIRED_INPUT: &str = "a required start input is empty";
const INVALID_INPUT_VALUE: &str = "start input value is not accepted";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFile {
    pub name: Option<String>,
    pub jobs: Vec<CiJobPlan>,
    pub dispatch: Option<Vec<CiInput>>,
}

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn refused_input(reason: &str, name: &str) -> Error {
    Error::Validation { reason: format!("{reason}: {name}") }
}

fn document<T: serde::de::DeserializeOwned>(yaml: &str) -> Result<T> {
    let limits = YamlLimits {
        bytes: MAX_WORKFLOW_BYTES,
        depth: MAX_YAML_DEPTH,
        events: MAX_YAML_EVENTS,
        nodes: MAX_YAML_NODES,
        anchors: MAX_YAML_ANCHORS,
        aliases: MAX_YAML_ALIASES,
        ..YamlLimits::strict(MAX_WORKFLOW_BYTES)
    };
    serde_saphyr::from_str_with_options(yaml, bounded_options(limits))
        .map_err(|error| Error::Validation { reason: format!("{WORKFLOW_UNREADABLE}: {error}") })
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn field_text(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(scalar)
}

fn needs_of(job: &Value) -> Vec<String> {
    match job.get("needs") {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(many)) => many.iter().filter_map(scalar).collect(),
        _ => Vec::new(),
    }
}

fn checked_input(input: CiInput) -> Result<CiInput> {
    let named = !input.name.is_empty()
        && input.name.len() <= CI_INPUT_NAME_BYTES
        && input.name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    let bounded = |text: &str| text.len() <= CI_INPUT_VALUE_BYTES;
    let described = input.description.as_deref().is_none_or(bounded)
        && input.default.as_deref().is_none_or(bounded);
    let chosen = match &input.kind {
        CiInputKind::Choice(choices) => {
            !choices.is_empty()
                && choices.len() <= CI_INPUT_CHOICE_LIMIT
                && choices.iter().all(|choice| bounded(choice))
        }
        CiInputKind::Text | CiInputKind::Boolean | CiInputKind::Number | CiInputKind::Array => true,
    };
    if named && described && chosen { Ok(input) } else { Err(refused(INPUT_UNUSABLE)) }
}

#[derive(Clone, Copy)]
enum Declared {
    Dispatch,
    PipelineInput,
    PipelineVariable,
}

fn declared_input(name: &str, declared: &Value, origin: Declared) -> Result<CiInput> {
    let choices: Vec<String> = match declared.get("options") {
        Some(Value::Array(values)) => values.iter().filter_map(scalar).collect(),
        _ => Vec::new(),
    };
    let kind = match field_text(declared, "type").as_deref() {
        Some(TYPE_BOOLEAN) => CiInputKind::Boolean,
        Some(TYPE_CHOICE) => CiInputKind::Choice(choices),
        Some(TYPE_NUMBER) => CiInputKind::Number,
        Some(TYPE_ARRAY) => CiInputKind::Array,
        _ if !choices.is_empty() => CiInputKind::Choice(choices),
        _ => CiInputKind::Text,
    };
    let listed = |value: &Value| value.is_array().then(|| value.to_string());
    let default = field_text(declared, "default")
        .or_else(|| declared.get("default").and_then(listed))
        .or_else(|| field_text(declared, "value"));
    let required = match declared.get("required") {
        Some(Value::Bool(required)) => *required,
        _ => matches!(origin, Declared::PipelineInput) && default.is_none(),
    };
    checked_input(CiInput {
        name: name.to_owned(),
        description: field_text(declared, "description"),
        default,
        required,
        variable: matches!(origin, Declared::PipelineVariable),
        kind,
    })
}

fn bounded_inputs(inputs: Vec<CiInput>) -> Result<Vec<CiInput>> {
    if inputs.len() > CI_INPUT_LIMIT {
        return Err(refused(TOO_MANY_INPUTS));
    }
    Ok(inputs)
}

fn dispatch_inputs(events: &Value) -> Result<Option<Vec<CiInput>>> {
    let declared = match events {
        Value::String(event) => return Ok((event == DISPATCH_EVENT).then(Vec::new)),
        Value::Array(events) => {
            let listed = events.iter().any(|event| event.as_str() == Some(DISPATCH_EVENT));
            return Ok(listed.then(Vec::new));
        }
        Value::Object(events) => match events.get(DISPATCH_EVENT) {
            Some(declared) => declared,
            None => return Ok(None),
        },
        Value::Null | Value::Bool(_) | Value::Number(_) => return Ok(None),
    };
    let inputs = match declared.get("inputs") {
        Some(Value::Object(inputs)) => inputs
            .iter()
            .map(|(name, input)| declared_input(name, input, Declared::Dispatch))
            .collect::<Result<Vec<_>>>()?,
        _ => Vec::new(),
    };
    bounded_inputs(inputs).map(Some)
}

pub fn parse_workflow(yaml: &str) -> Result<WorkflowFile> {
    if yaml.len() > MAX_WORKFLOW_BYTES {
        return Err(refused(WORKFLOW_TOO_LARGE));
    }
    let root: Value = document(yaml)?;
    let jobs = match root.get("jobs") {
        Some(Value::Object(jobs)) => jobs
            .iter()
            .map(|(key, job)| CiJobPlan {
                key: key.clone(),
                name: field_text(job, "name"),
                needs: needs_of(job),
            })
            .collect(),
        _ => Vec::new(),
    };
    let dispatch = match root.get("on") {
        Some(events) => dispatch_inputs(events)?,
        None => None,
    };
    Ok(WorkflowFile { name: field_text(&root, "name"), jobs, dispatch })
}

fn documents(yaml: &str) -> Vec<String> {
    let mut documents = vec![String::new()];
    for line in yaml.lines() {
        if line.trim_end() == DOCUMENT_MARKER {
            documents.push(String::new());
        } else if let Some(document) = documents.last_mut() {
            document.push_str(line);
            document.push('\n');
        }
    }
    documents.retain(|document| !document.trim().is_empty());
    documents
}

#[derive(Deserialize)]
struct PipelineDocument {
    #[serde(default)]
    spec: Option<Value>,
    #[serde(default)]
    variables: Option<Value>,
}

pub fn parse_pipeline_inputs(yaml: &str) -> Result<Vec<CiInput>> {
    if yaml.len() > MAX_WORKFLOW_BYTES {
        return Err(refused(WORKFLOW_TOO_LARGE));
    }
    let mut inputs = Vec::new();
    for text in documents(yaml) {
        let parsed: PipelineDocument = document(&text)?;
        if let Some(Value::Object(declared)) = parsed.spec.as_ref().and_then(|s| s.get("inputs")) {
            for (name, input) in declared {
                inputs.push(declared_input(name, input, Declared::PipelineInput)?);
            }
        }
        if let Some(Value::Object(variables)) = parsed.variables {
            for (name, variable) in &variables {
                if variable.get("description").is_some() {
                    inputs.push(declared_input(name, variable, Declared::PipelineVariable)?);
                }
            }
        }
    }
    bounded_inputs(inputs)
}

pub fn typed_value(kind: &CiInputKind, value: &str) -> Option<Value> {
    match kind {
        CiInputKind::Text => Some(Value::from(value)),
        CiInputKind::Boolean => (value == CI_TRUE_VALUE || value == CI_FALSE_VALUE)
            .then(|| Value::Bool(value == CI_TRUE_VALUE)),
        CiInputKind::Number => serde_json::from_str(value).ok().filter(Value::is_number),
        CiInputKind::Array => serde_json::from_str(value).ok().filter(Value::is_array),
        CiInputKind::Choice(choices) => {
            choices.iter().any(|choice| choice == value).then(|| Value::from(value))
        }
    }
}

pub fn checked_values(
    inputs: &[CiInput],
    values: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    if let Some(unknown) = values.keys().find(|name| !inputs.iter().any(|i| &i.name == *name)) {
        return Err(refused_input(UNKNOWN_INPUT, unknown));
    }
    let mut checked = BTreeMap::new();
    for input in inputs {
        let value = values.get(&input.name).filter(|value| !value.is_empty());
        let Some(value) = value else {
            if input.required && input.default.is_none() {
                return Err(refused_input(REQUIRED_INPUT, &input.name));
            }
            continue;
        };
        let accepted = value.len() <= CI_INPUT_VALUE_BYTES
            && !value.contains('\0')
            && typed_value(&input.kind, value).is_some();
        if !accepted {
            return Err(refused_input(INVALID_INPUT_VALUE, &input.name));
        }
        checked.insert(input.name.clone(), value.clone());
    }
    Ok(checked)
}

fn plan_matches(plan: &CiJobPlan, job_name: &str) -> bool {
    let declared = plan.name.as_deref().unwrap_or(&plan.key);
    match declared.split_once(EXPRESSION_OPEN) {
        Some((prefix, _)) => !prefix.is_empty() && job_name.starts_with(prefix),
        None => job_name.strip_prefix(declared).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with(MATRIX_SEPARATOR)
                || rest.starts_with(CALL_SEPARATOR)
        }),
    }
}

pub fn link_needs(jobs: &mut [CiJob], plans: &[CiJobPlan]) {
    let mut ids_by_key: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut plan_of_job = Vec::with_capacity(jobs.len());
    for job in jobs.iter() {
        let plan = plans.iter().find(|plan| plan_matches(plan, &job.name));
        if let Some(plan) = plan {
            ids_by_key.entry(&plan.key).or_default().push(job.id.clone());
        }
        plan_of_job.push(plan);
    }
    for (job, plan) in jobs.iter_mut().zip(plan_of_job) {
        let Some(plan) = plan else { continue };
        job.needs = plan
            .needs
            .iter()
            .filter_map(|key| ids_by_key.get(key.as_str()))
            .flatten()
            .cloned()
            .collect();
    }
}

pub fn job_columns(jobs: &[CiJob]) -> Vec<Vec<usize>> {
    let depths = if jobs.iter().any(|job| !job.needs.is_empty()) {
        need_depths(jobs)
    } else {
        stage_depths(jobs)
    };
    let mut columns: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, depth) in depths.into_iter().enumerate() {
        columns.entry(depth).or_default().push(index);
    }
    columns.into_values().collect()
}

fn stage_depths(jobs: &[CiJob]) -> Vec<usize> {
    let mut stages: Vec<Option<&str>> = Vec::new();
    jobs.iter()
        .map(|job| {
            let stage = job.stage.as_deref();
            match stages.iter().position(|known| *known == stage) {
                Some(depth) => depth,
                None => {
                    stages.push(stage);
                    stages.len() - 1
                }
            }
        })
        .collect()
}

fn need_depths(jobs: &[CiJob]) -> Vec<usize> {
    let index: BTreeMap<&str, usize> =
        jobs.iter().enumerate().map(|(row, job)| (job.id.as_str(), row)).collect();
    let ranks = stage_depths(jobs);
    let mut depths = vec![0; jobs.len()];
    let mut settled = BTreeSet::new();
    for _ in 0..jobs.len() {
        let mut moved = false;
        for (row, job) in jobs.iter().enumerate() {
            if settled.contains(&row) {
                continue;
            }
            let parents: Vec<usize> = if job.needs.is_empty() {
                (0..jobs.len()).filter(|other| ranks.get(*other) < ranks.get(row)).collect()
            } else {
                job.needs.iter().filter_map(|id| index.get(id.as_str()).copied()).collect()
            };
            if parents.iter().all(|parent| settled.contains(parent)) {
                let depth = parents.iter().filter_map(|p| depths.get(*p)).map(|d| d + 1).max();
                if let (Some(depth), Some(slot)) = (depth, depths.get_mut(row)) {
                    *slot = depth;
                }
                settled.insert(row);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    depths
}
