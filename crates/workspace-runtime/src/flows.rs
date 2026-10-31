use std::collections::{BTreeMap, HashMap, HashSet};

use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
    FlowRecord, FlowSimulation, FlowSimulationEvent,
};

use crate::flow_execution::{
    OUTCOME_ACCEPTED, OUTCOME_CHANGES_NEEDED, OUTCOME_COMPLETED, OUTCOME_FAILED, OUTCOME_PASSED,
};

pub const FLOW_SCHEMA_VERSION: u32 = 1;
const FIRST_SAVED_VERSION: u32 = 1;
pub const MAX_FLOW_NODES: usize = 60;
pub const MAX_FLOW_EDGES: usize = 180;
pub const MAX_FLOW_STEPS: u32 = 500;
pub const MAX_FLOW_AGENTS: u32 = 16;
pub const MAX_FLOW_RETRIES: u32 = 10;
pub const MAX_FLOW_YAML_BYTES: usize = 250_000;
pub const MAX_FLOW_TEXT_CHARS: usize = 150;
pub const MAX_FLOW_POSITION: i32 = 6_000;
pub const BUILTIN_FLOW_ID: &str = "implement-review-deliver";
pub const BUILTIN_FLOW_NAME: &str = "Implement, review & deliver";
const DEFAULT_PROVIDER: &str = "auto";
const DEFAULT_ROLE: &str = "From task plan";
const ISOLATED_WORKSPACE: &str = "isolated";
const BUILTIN_MAX_PARALLEL_AGENTS: u32 = 3;
const BUILTIN_MAX_STEPS: u32 = 100;
const BUILTIN_MAX_ATTEMPTS: u32 = 2;
const SUPPORTED_PROVIDERS: [&str; 5] = ["auto", "codex", "antigravity", "openrouter", "dsh"];

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

pub fn outcomes(kind: FlowNodeType) -> &'static [&'static str] {
    match kind {
        FlowNodeType::PackageReceived => &["received"],
        FlowNodeType::AgentsPlan | FlowNodeType::DeliveryHarvest => &[OUTCOME_COMPLETED],
        FlowNodeType::AgentsRun => &[OUTCOME_COMPLETED, OUTCOME_FAILED],
        FlowNodeType::AgentsReview => &[OUTCOME_ACCEPTED, OUTCOME_CHANGES_NEEDED],
        FlowNodeType::ControlRetry => &["retry", "exhausted"],
        FlowNodeType::DeliveryIntegrate => &[OUTCOME_PASSED, OUTCOME_FAILED],
        FlowNodeType::ControlAttention | FlowNodeType::DeliveryCleanup => &[],
    }
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= MAX_FLOW_TEXT_CHARS
        && value.chars().all(|character| !character.is_control())
}

fn valid_id(value: &str) -> bool {
    valid_text(value)
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn validate_settings(node: &FlowNode, max_parallel_agents: u32) -> Result<()> {
    let settings = &node.settings;
    let valid = match node.kind {
        FlowNodeType::AgentsRun => {
            let concurrency =
                settings.concurrency.ok_or_else(|| rejected(FlowRejection::Settings))?;
            let role = settings.role.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            let provider =
                settings.provider.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            let workspace =
                settings.workspace.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            concurrency >= 1
                && concurrency <= max_parallel_agents
                && valid_text(role)
                && SUPPORTED_PROVIDERS.contains(&provider)
                && workspace == ISOLATED_WORKSPACE
                && settings.max_attempts.is_none()
        }
        FlowNodeType::ControlRetry => {
            matches!(settings.max_attempts, Some(1..=MAX_FLOW_RETRIES))
                && settings.role.is_none()
                && settings.provider.is_none()
                && settings.concurrency.is_none()
                && settings.workspace.is_none()
        }
        _ => settings == &FlowNodeSettings::default(),
    };
    if valid { Ok(()) } else { Err(rejected(FlowRejection::Settings)) }
}

fn visit_cycle(
    id: &str,
    edges: &HashMap<&str, Vec<&str>>,
    visiting: &mut HashSet<String>,
    visited: &mut HashSet<String>,
) -> Result<()> {
    if visiting.contains(id) {
        return Err(rejected(FlowRejection::UnboundedCycle));
    }
    if visited.contains(id) {
        return Ok(());
    }
    visiting.insert(id.to_owned());
    if let Some(targets) = edges.get(id) {
        for target in targets {
            visit_cycle(target, edges, visiting, visited)?;
        }
    }
    visiting.remove(id);
    visited.insert(id.to_owned());
    Ok(())
}

pub fn validate_draft(definition: &FlowDefinition) -> Result<()> {
    if definition.version != FLOW_SCHEMA_VERSION {
        return Err(rejected(FlowRejection::Version));
    }
    if !valid_id(&definition.id) || !valid_text(&definition.name) {
        return Err(rejected(FlowRejection::Identity));
    }
    if !(1..=MAX_FLOW_AGENTS).contains(&definition.limits.max_parallel_agents)
        || !(1..=MAX_FLOW_STEPS).contains(&definition.limits.max_steps)
    {
        return Err(rejected(FlowRejection::Limits));
    }
    if definition.nodes.is_empty()
        || definition.nodes.len() > MAX_FLOW_NODES
        || definition.edges.len() > MAX_FLOW_EDGES
    {
        return Err(rejected(FlowRejection::Size));
    }
    let mut nodes = HashMap::new();
    for node in &definition.nodes {
        if !valid_id(&node.id) || nodes.insert(node.id.as_str(), node).is_some() {
            return Err(rejected(FlowRejection::NodeId));
        }
        if !valid_text(&node.label)
            || !(0..=MAX_FLOW_POSITION).contains(&node.position.x)
            || !(0..=MAX_FLOW_POSITION).contains(&node.position.y)
        {
            return Err(rejected(FlowRejection::NodeShape));
        }
    }
    Ok(())
}

pub fn validate(definition: &FlowDefinition) -> Result<()> {
    validate_draft(definition)?;
    let nodes: HashMap<_, _> =
        definition.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    for node in &definition.nodes {
        validate_settings(node, definition.limits.max_parallel_agents)?;
    }
    let triggers: Vec<_> =
        definition.nodes.iter().filter(|node| node.kind == FlowNodeType::PackageReceived).collect();
    if triggers.len() != 1 {
        return Err(rejected(FlowRejection::Trigger));
    }
    if !definition.nodes.iter().any(|node| node.kind == FlowNodeType::AgentsRun) {
        return Err(rejected(FlowRejection::Worker));
    }
    let mut wired = HashSet::new();
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &definition.edges {
        let source =
            nodes.get(edge.from.as_str()).ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
        if !nodes.contains_key(edge.to.as_str()) {
            return Err(rejected(FlowRejection::UnknownNode));
        }
        if nodes
            .get(edge.to.as_str())
            .is_some_and(|node| node.kind == FlowNodeType::PackageReceived)
        {
            return Err(rejected(FlowRejection::Trigger));
        }
        if !outcomes(source.kind).contains(&edge.outcome.as_str()) {
            return Err(rejected(FlowRejection::UnknownOutcome));
        }
        if !wired.insert((edge.from.as_str(), edge.outcome.as_str())) {
            return Err(rejected(FlowRejection::DuplicateOutcome));
        }
        adjacency.entry(&edge.from).or_default().push(&edge.to);
    }
    for node in &definition.nodes {
        for outcome in outcomes(node.kind) {
            if !wired.contains(&(node.id.as_str(), outcome)) {
                return Err(rejected(FlowRejection::UnwiredOutcome));
            }
        }
    }
    let mut reached = HashSet::new();
    let mut pending = vec![triggers[0].id.as_str()];
    while let Some(id) = pending.pop() {
        if reached.insert(id)
            && let Some(targets) = adjacency.get(id)
        {
            pending.extend(targets);
        }
    }
    let cycle_adjacency: HashMap<_, _> = definition
        .edges
        .iter()
        .filter(|edge| {
            edge.outcome != "retry"
                || nodes
                    .get(edge.from.as_str())
                    .is_none_or(|node| node.kind != FlowNodeType::ControlRetry)
        })
        .fold(HashMap::<&str, Vec<&str>>::new(), |mut adjacency, edge| {
            adjacency.entry(&edge.from).or_default().push(&edge.to);
            adjacency
        });
    let mut visiting = HashSet::new();
    let mut visited = HashSet::new();
    for id in nodes.keys() {
        visit_cycle(id, &cycle_adjacency, &mut visiting, &mut visited)?;
    }
    if reached.len() != nodes.len() {
        return Err(rejected(FlowRejection::Unreachable));
    }
    Ok(())
}

pub fn import_yaml(yaml: &str) -> Result<FlowDefinition> {
    let definition = parse_draft_yaml(yaml)?;
    validate(&definition)?;
    Ok(definition)
}

pub fn parse_draft_yaml(yaml: &str) -> Result<FlowDefinition> {
    if yaml.len() > MAX_FLOW_YAML_BYTES {
        return Err(rejected(FlowRejection::Yaml));
    }
    let definition = serde_saphyr::from_str(yaml).map_err(|_| rejected(FlowRejection::Yaml))?;
    validate_draft(&definition)?;
    Ok(definition)
}

pub fn export_yaml(definition: &FlowDefinition) -> Result<String> {
    validate(definition)?;
    render_draft_yaml(definition)
}

pub fn render_draft_yaml(definition: &FlowDefinition) -> Result<String> {
    if definition.nodes.len() > MAX_FLOW_NODES || definition.edges.len() > MAX_FLOW_EDGES {
        return Err(rejected(FlowRejection::Size));
    }
    let yaml = serde_saphyr::to_string(definition).map_err(|_| rejected(FlowRejection::Yaml))?;
    if yaml.len() > MAX_FLOW_YAML_BYTES {
        return Err(rejected(FlowRejection::Yaml));
    }
    Ok(yaml)
}

pub fn simulate(
    definition: &FlowDefinition,
    choices: BTreeMap<String, String>,
) -> Result<FlowSimulation> {
    validate(definition)?;
    let nodes: HashMap<_, _> =
        definition.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    for (id, outcome) in &choices {
        let node =
            nodes.get(id.as_str()).ok_or_else(|| rejected(FlowRejection::SimulationChoice))?;
        if node.kind == FlowNodeType::ControlRetry
            || !outcomes(node.kind).contains(&outcome.as_str())
        {
            return Err(rejected(FlowRejection::SimulationChoice));
        }
    }
    let trigger = definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::PackageReceived)
        .ok_or_else(|| rejected(FlowRejection::Trigger))?;
    let mut current = trigger.id.as_str();
    let mut attempts: HashMap<&str, u32> = HashMap::new();
    let mut events = Vec::new();
    for _ in 0..definition.limits.max_steps {
        let node = nodes.get(current).ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
        let attempt = if node.kind == FlowNodeType::ControlRetry {
            let entry = attempts.entry(current).or_insert(0);
            *entry += 1;
            *entry
        } else {
            0
        };
        let outcome = if node.kind == FlowNodeType::ControlRetry {
            if attempt
                <= node.settings.max_attempts.ok_or_else(|| rejected(FlowRejection::Settings))?
            {
                Some("retry")
            } else {
                Some("exhausted")
            }
        } else if let Some(choice) = choices.get(current) {
            Some(choice.as_str())
        } else {
            outcomes(node.kind).first().copied()
        };
        events.push(FlowSimulationEvent {
            node_id: current.to_owned(),
            outcome: outcome.map(str::to_owned),
            attempt,
        });
        let Some(outcome) = outcome else {
            return Ok(FlowSimulation { definition: definition.clone(), choices, events });
        };
        current = definition
            .edges
            .iter()
            .find(|edge| edge.from == current && edge.outcome == outcome)
            .map(|edge| edge.to.as_str())
            .ok_or_else(|| rejected(FlowRejection::UnwiredOutcome))?;
    }
    Err(rejected(FlowRejection::SimulationLimit))
}

pub fn built_in_definition() -> FlowDefinition {
    let nodes = [
        ("package", FlowNodeType::PackageReceived, "Package received", 40, 80),
        ("plan", FlowNodeType::AgentsPlan, "Plan tasks", 290, 80),
        ("implement", FlowNodeType::AgentsRun, "Run agents", 540, 80),
        ("review", FlowNodeType::AgentsReview, "Review", 790, 80),
        ("repair", FlowNodeType::ControlRetry, "Repair", 540, 300),
        ("attention", FlowNodeType::ControlAttention, "Needs attention", 1040, 300),
        ("harvest", FlowNodeType::DeliveryHarvest, "Harvest", 790, 530),
        ("integrate", FlowNodeType::DeliveryIntegrate, "Gate & integrate", 1040, 530),
        ("cleanup", FlowNodeType::DeliveryCleanup, "Cleanup", 1290, 530),
    ]
    .into_iter()
    .map(|(id, kind, label, x, y)| FlowNode {
        id: id.to_owned(),
        kind,
        label: label.to_owned(),
        position: FlowPosition { x, y },
        settings: match kind {
            FlowNodeType::AgentsRun => FlowNodeSettings {
                role: Some(DEFAULT_ROLE.to_owned()),
                provider: Some(DEFAULT_PROVIDER.to_owned()),
                concurrency: Some(BUILTIN_MAX_PARALLEL_AGENTS),
                workspace: Some(ISOLATED_WORKSPACE.to_owned()),
                ..FlowNodeSettings::default()
            },
            FlowNodeType::ControlRetry => FlowNodeSettings {
                max_attempts: Some(BUILTIN_MAX_ATTEMPTS),
                ..FlowNodeSettings::default()
            },
            _ => FlowNodeSettings::default(),
        },
    })
    .collect();
    let edges = [
        ("package", "received", "plan"),
        ("plan", OUTCOME_COMPLETED, "implement"),
        ("implement", OUTCOME_COMPLETED, "review"),
        ("implement", OUTCOME_FAILED, "repair"),
        ("review", OUTCOME_ACCEPTED, "harvest"),
        ("review", OUTCOME_CHANGES_NEEDED, "repair"),
        ("repair", "retry", "implement"),
        ("repair", "exhausted", "attention"),
        ("harvest", OUTCOME_COMPLETED, "integrate"),
        ("integrate", OUTCOME_PASSED, "cleanup"),
        ("integrate", OUTCOME_FAILED, "repair"),
    ]
    .into_iter()
    .map(|(from, outcome, to)| FlowEdge {
        from: from.to_owned(),
        outcome: outcome.to_owned(),
        to: to.to_owned(),
    })
    .collect();
    FlowDefinition {
        version: FLOW_SCHEMA_VERSION,
        id: BUILTIN_FLOW_ID.to_owned(),
        name: BUILTIN_FLOW_NAME.to_owned(),
        limits: FlowLimits {
            max_parallel_agents: BUILTIN_MAX_PARALLEL_AGENTS,
            max_steps: BUILTIN_MAX_STEPS,
        },
        nodes,
        edges,
    }
}

pub async fn ensure_builtin(sql: &store::SqlStore) -> Result<()> {
    let built_in = built_in_definition();
    match sql.get_flow(built_in.id.clone()).await {
        Ok(_) => Ok(()),
        Err(Error::Flow { reason: FlowRejection::NotFound }) => {
            match sql.create_flow(built_in).await {
                Ok(record) => {
                    sql.save_flow_version(record.summary.id, validate).await?;
                    Ok(())
                }
                Err(Error::Flow { reason: FlowRejection::DuplicateId }) => Ok(()),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

pub async fn synchronize_record(sql: &store::SqlStore, record: FlowRecord) -> Result<()> {
    let id = record.summary.id.clone();
    validate_draft(&record.draft)?;
    let version_count = usize::try_from(record.summary.latest_version)
        .map_err(|_| rejected(FlowRejection::Size))?;
    if record.summary.archived
        || record.draft.id != id
        || record.summary.name != record.draft.name
        || record.versions.is_empty()
        || version_count != record.versions.len()
    {
        return Err(rejected(FlowRejection::VersionNotFound));
    }
    let mut versions = record.versions;
    versions.sort_by_key(|version| version.number);
    for (index, version) in versions.iter().enumerate() {
        let offset = u32::try_from(index).map_err(|_| rejected(FlowRejection::Size))?;
        let expected =
            FIRST_SAVED_VERSION.checked_add(offset).ok_or_else(|| rejected(FlowRejection::Size))?;
        if version.number != expected || version.definition.id != id {
            return Err(rejected(FlowRejection::VersionNotFound));
        }
        validate(&version.definition)?;
    }
    ensure_builtin(sql).await?;
    let existing = match sql.get_flow(id.clone()).await {
        Ok(existing) => existing,
        Err(Error::Flow { reason: FlowRejection::NotFound }) => {
            match sql.create_flow(record.draft.clone()).await {
                Ok(created) => created,
                Err(Error::Flow { reason: FlowRejection::DuplicateId }) => {
                    sql.get_flow(id.clone()).await?
                }
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    if existing.versions.len() > versions.len() {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    for (index, version) in existing.versions.iter().enumerate() {
        if version != &versions[index] {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
    }
    for version in versions.into_iter().skip(existing.versions.len()) {
        sql.save_flow_draft(version.definition.clone()).await?;
        let saved = sql.save_flow_version(id.clone(), validate).await?;
        if saved != version {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
    }
    sql.save_flow_draft(record.draft).await?;
    if existing.summary.archived {
        sql.set_flow_archived(id, false).await?;
    }
    Ok(())
}
