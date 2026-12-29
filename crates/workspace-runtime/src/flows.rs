use std::collections::{BTreeMap, HashMap, HashSet};

use shared_errors::{Error, FlowRejection, Result};
use shared_types::AgentCli;
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::AgentRunInput;
use shared_types::agent_tooling::ModelField;
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeSettings, FlowNodeType, FlowPosition,
    FlowRecord, FlowSimulation, FlowSimulationEvent,
};
use shared_types::release_flow::{FlowReleaseSettings, PromotionMode};

use crate::agent_run_accounts::{require_unpaused, tool_for_cli};
use crate::flow_execution::{
    OUTCOME_ACCEPTED, OUTCOME_CHANGES_NEEDED, OUTCOME_COMPLETED, OUTCOME_FAILED, OUTCOME_PASSED,
};

pub const FLOW_SCHEMA_VERSION: u32 = 1;
pub const RELEASE_FLOW_ID: &str = "release";
const RELEASE_FLOW_NAME: &str = "Release";
const RELEASE_REMOTE: &str = "origin";
const RELEASE_SOURCE_BRANCH: &str = "dev";
const RELEASE_STAGE_BRANCH: &str = "staging";
const RELEASE_BRANCH: &str = "main";
const RELEASE_COMMAND: &str = "make test";
const RELEASE_COMMAND_TIMEOUT_SECS: u64 = 600;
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
pub const BUILTIN_FIRST_VERSION: u32 = 1;
pub const BUILTIN_FLOW_VERSION: u32 = 2;
const DEFAULT_ROLE: &str = "From task plan";
const ISOLATED_WORKSPACE: &str = "isolated";
const BUILTIN_MAX_PARALLEL_AGENTS: u32 = 3;
const BUILTIN_MAX_STEPS: u32 = 100;
const BUILTIN_MAX_ATTEMPTS: u32 = 2;
pub const FLOW_NODE_WIDTH: i32 = 168;
const BUILTIN_WIRE_ROOM: i32 = 128;
pub(crate) const BUILTIN_COLUMN_PITCH: i32 = FLOW_NODE_WIDTH + BUILTIN_WIRE_ROOM;
pub(crate) const BUILTIN_ORIGIN_X: i32 = 40;
pub const FLOW_AGENT_AUTOMATIC: &str = "auto";
pub const FLOW_AGENT_CODEX: &str = "codex";
pub const FLOW_AGENT_CLAUDE: &str = "claude";
pub const FLOW_AGENT_ANTIGRAVITY: &str = "antigravity";
pub const FLOW_AGENT_CHOICES: [&str; 4] =
    [FLOW_AGENT_AUTOMATIC, FLOW_AGENT_CODEX, FLOW_AGENT_CLAUDE, FLOW_AGENT_ANTIGRAVITY];
const ACCOUNT_PREFIX: &str = "account:";
const CODEX_MODEL_PREFIX: &str = "gpt-";
const CLAUDE_MODEL_PREFIX: &str = "claude-";

pub fn offered_flow_agents() -> impl Iterator<Item = &'static str> {
    FLOW_AGENT_CHOICES.into_iter().filter(|agent| {
        !matches!(
            FlowAgent::parse(agent),
            Ok(FlowAgent::Chosen { cli, .. }) if require_unpaused(tool_for_cli(cli)).is_err()
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAgent {
    Automatic,
    Chosen { cli: AgentCli, model: Option<ModelField> },
    Account(AccountId),
}

impl FlowAgent {
    pub fn account_value(account: &AccountId) -> String {
        format!("{ACCOUNT_PREFIX}{account}")
    }

    pub fn parse(value: &str) -> Result<Self> {
        if let Some(account) = value.strip_prefix(ACCOUNT_PREFIX) {
            return AccountId::try_from(account.to_owned())
                .map(Self::Account)
                .map_err(|_| rejected(FlowRejection::UnknownAgent));
        }
        let (cli, model) = match value {
            FLOW_AGENT_AUTOMATIC => return Ok(Self::Automatic),
            FLOW_AGENT_CODEX => (AgentCli::Codex, None),
            FLOW_AGENT_CLAUDE => (AgentCli::ClaudeCode, None),
            FLOW_AGENT_ANTIGRAVITY => (AgentCli::Antigravity, None),
            model if model.starts_with(CODEX_MODEL_PREFIX) => (AgentCli::Codex, Some(model)),
            model if model.starts_with(CLAUDE_MODEL_PREFIX) => (AgentCli::ClaudeCode, Some(model)),
            _ => return Err(rejected(FlowRejection::UnknownAgent)),
        };
        let model = model.map(|model| ModelField::new(model.to_owned())).transpose()?;
        Ok(Self::Chosen { cli, model })
    }

    pub fn select(&self, input: AgentRunInput) -> AgentRunInput {
        match self {
            Self::Automatic => input,
            Self::Chosen { cli, model: None } => input.with_selected_cli(*cli),
            Self::Chosen { cli, model: Some(model) } => {
                input.with_selected_cli(*cli).with_provider_model(model.clone())
            }
            Self::Account(account) => input.with_account_pin(account.clone()),
        }
    }
}

pub(crate) fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

pub(crate) fn valid_limits(limits: &FlowLimits) -> bool {
    (1..=MAX_FLOW_AGENTS).contains(&limits.max_parallel_agents)
        && (1..=MAX_FLOW_STEPS).contains(&limits.max_steps)
}

pub(crate) fn valid_position(position: &FlowPosition) -> bool {
    let range = 0..=MAX_FLOW_POSITION;
    range.contains(&position.x) && range.contains(&position.y)
}

pub fn outcomes(kind: FlowNodeType) -> &'static [&'static str] {
    match kind {
        FlowNodeType::ReleaseFetch
        | FlowNodeType::ReleasePromote
        | FlowNodeType::ReleaseTag
        | FlowNodeType::ReleasePush
        | FlowNodeType::ReleaseCommand => &[OUTCOME_COMPLETED],
        FlowNodeType::PackageReceived => &["received"],
        FlowNodeType::AgentsPlan | FlowNodeType::DeliveryHarvest => &[OUTCOME_COMPLETED],
        FlowNodeType::AgentsRun => &[OUTCOME_COMPLETED, OUTCOME_FAILED],
        FlowNodeType::AgentsReview => &[OUTCOME_ACCEPTED, OUTCOME_CHANGES_NEEDED],
        FlowNodeType::ControlRetry => &["retry", "exhausted"],
        FlowNodeType::DeliveryIntegrate => &[OUTCOME_PASSED, OUTCOME_FAILED],
        FlowNodeType::ControlAttention | FlowNodeType::DeliveryCleanup => &[],
    }
}

pub(crate) fn valid_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= MAX_FLOW_TEXT_CHARS
        && value.chars().all(|character| !character.is_control())
}

fn valid_id(value: &str) -> bool {
    valid_text(value)
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub(crate) fn validate_settings(node: &FlowNode, max_parallel_agents: u32) -> Result<()> {
    if node.kind.is_release() {
        return crate::release_validation::settings(node);
    }
    let settings = &node.settings;
    if settings.release.is_some() {
        return Err(rejected(FlowRejection::Settings));
    }
    let valid = match node.kind {
        FlowNodeType::AgentsRun => {
            let concurrency =
                settings.concurrency.ok_or_else(|| rejected(FlowRejection::Settings))?;
            let role = settings.role.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            let provider =
                settings.provider.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            let workspace =
                settings.workspace.as_deref().ok_or_else(|| rejected(FlowRejection::Settings))?;
            FlowAgent::parse(provider)?;
            concurrency >= 1
                && concurrency <= max_parallel_agents
                && valid_text(role)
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
    if !valid_limits(&definition.limits) {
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
        if !valid_text(&node.label) || !valid_position(&node.position) {
            return Err(rejected(FlowRejection::NodeShape));
        }
    }
    let dangling = definition.edges.iter().any(|edge| {
        !nodes.contains_key(edge.from.as_str()) || !nodes.contains_key(edge.to.as_str())
    });
    if dangling {
        return Err(rejected(FlowRejection::UnknownNode));
    }
    Ok(())
}

fn reachable(definition: &FlowDefinition) -> HashSet<&str> {
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &definition.edges {
        adjacency.entry(&edge.from).or_default().push(&edge.to);
    }
    let mut reached = HashSet::new();
    let mut pending: Vec<&str> = definition
        .nodes
        .iter()
        .filter(|node| node.kind == FlowNodeType::PackageReceived)
        .map(|node| node.id.as_str())
        .collect();
    while let Some(id) = pending.pop() {
        if reached.insert(id)
            && let Some(targets) = adjacency.get(id)
        {
            pending.extend(targets);
        }
    }
    reached
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowNodeProblem {
    Settings,
    UnwiredOutcome,
    Unreachable,
}

pub fn node_problems(definition: &FlowDefinition) -> HashMap<&str, FlowNodeProblem> {
    let wired: HashSet<(&str, &str)> =
        definition.edges.iter().map(|edge| (edge.from.as_str(), edge.outcome.as_str())).collect();
    let reached = reachable(definition);
    definition
        .nodes
        .iter()
        .filter_map(|node| {
            let id = node.id.as_str();
            let problem = if validate_settings(node, definition.limits.max_parallel_agents).is_err()
            {
                FlowNodeProblem::Settings
            } else if outcomes(node.kind).iter().any(|outcome| !wired.contains(&(id, *outcome))) {
                FlowNodeProblem::UnwiredOutcome
            } else if !reached.contains(id) {
                FlowNodeProblem::Unreachable
            } else {
                return None;
            };
            Some((id, problem))
        })
        .collect()
}

pub fn validate(definition: &FlowDefinition) -> Result<()> {
    validate_draft(definition)?;
    let nodes: HashMap<_, _> =
        definition.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    for node in &definition.nodes {
        validate_settings(node, definition.limits.max_parallel_agents)?;
    }
    let triggers =
        definition.nodes.iter().filter(|node| node.kind == FlowNodeType::PackageReceived).count();
    if triggers != 1 {
        return Err(rejected(FlowRejection::Trigger));
    }
    crate::release_validation::definition(definition)?;
    if !definition
        .nodes
        .iter()
        .any(|node| node.kind == FlowNodeType::AgentsRun || node.kind.is_release())
    {
        return Err(rejected(FlowRejection::Worker));
    }
    let mut wired = HashSet::new();
    for edge in &definition.edges {
        let source =
            nodes.get(edge.from.as_str()).ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
        let target =
            nodes.get(edge.to.as_str()).ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
        if target.kind == FlowNodeType::PackageReceived {
            return Err(rejected(FlowRejection::Trigger));
        }
        if !outcomes(source.kind).contains(&edge.outcome.as_str()) {
            return Err(rejected(FlowRejection::UnknownOutcome));
        }
        if !wired.insert((edge.from.as_str(), edge.outcome.as_str())) {
            return Err(rejected(FlowRejection::DuplicateOutcome));
        }
    }
    for node in &definition.nodes {
        for outcome in outcomes(node.kind) {
            if !wired.contains(&(node.id.as_str(), outcome)) {
                return Err(rejected(FlowRejection::UnwiredOutcome));
            }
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
    if reachable(definition).len() != nodes.len() {
        return Err(rejected(FlowRejection::Unreachable));
    }
    Ok(())
}

pub fn import_yaml(yaml: &str) -> Result<FlowDefinition> {
    let definition = parse_draft_yaml(yaml)?;
    validate(&definition)?;
    Ok(definition)
}

pub fn ensure_yaml_within_limit(yaml: &str) -> Result<()> {
    if yaml.len() > MAX_FLOW_YAML_BYTES {
        return Err(rejected(FlowRejection::Yaml));
    }
    Ok(())
}

pub fn parse_draft_yaml(yaml: &str) -> Result<FlowDefinition> {
    ensure_yaml_within_limit(yaml)?;
    let definition = serde_saphyr::from_str(yaml).map_err(|error| {
        rejected(match error.location() {
            Some(at) if at.line() > 0 => {
                FlowRejection::YamlSyntax { line: at.line(), column: at.column() }
            }
            Some(_) | None => FlowRejection::Yaml,
        })
    })?;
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

pub fn default_settings(kind: FlowNodeType, concurrency: u32) -> FlowNodeSettings {
    match kind {
        FlowNodeType::AgentsRun => FlowNodeSettings {
            role: Some(DEFAULT_ROLE.to_owned()),
            provider: Some(FLOW_AGENT_AUTOMATIC.to_owned()),
            concurrency: Some(concurrency),
            workspace: Some(ISOLATED_WORKSPACE.to_owned()),
            ..FlowNodeSettings::default()
        },
        FlowNodeType::ControlRetry => FlowNodeSettings {
            max_attempts: Some(BUILTIN_MAX_ATTEMPTS),
            ..FlowNodeSettings::default()
        },
        FlowNodeType::ReleaseFetch => {
            released(FlowReleaseSettings::Fetch { remote: RELEASE_REMOTE.to_owned() })
        }
        FlowNodeType::ReleasePromote => {
            released(promotion(RELEASE_SOURCE_BRANCH, RELEASE_STAGE_BRANCH))
        }
        FlowNodeType::ReleaseTag => {
            released(FlowReleaseSettings::Tag { branch: RELEASE_BRANCH.to_owned(), message: None })
        }
        FlowNodeType::ReleasePush => {
            released(FlowReleaseSettings::Push { remote: RELEASE_REMOTE.to_owned() })
        }
        FlowNodeType::ReleaseCommand => released(FlowReleaseSettings::Command {
            branch: RELEASE_BRANCH.to_owned(),
            command: RELEASE_COMMAND.to_owned(),
            timeout_secs: RELEASE_COMMAND_TIMEOUT_SECS,
        }),
        _ => FlowNodeSettings::default(),
    }
}

fn released(release: FlowReleaseSettings) -> FlowNodeSettings {
    FlowNodeSettings { release: Some(release), ..FlowNodeSettings::default() }
}

fn promotion(from: &str, to: &str) -> FlowReleaseSettings {
    FlowReleaseSettings::Promote {
        remote: RELEASE_REMOTE.to_owned(),
        from: from.to_owned(),
        to: to.to_owned(),
        mode: PromotionMode::FastForwardOnly,
    }
}

const BUILTIN_STEP_NAMES: [(&str, &str); 9] = [
    ("package", "Task received"),
    ("plan", "Plan the tasks"),
    ("implement", "Do the work"),
    ("review", "Review"),
    ("repair", "Try again"),
    ("attention", "Ask a person"),
    ("harvest", "Collect the work"),
    ("integrate", "Test and merge"),
    ("cleanup", "Tidy up"),
];
const RELEASE_STEP_NAMES: [(&str, &str); 7] = [
    ("package", "Task received"),
    ("fetch", "Update from the server"),
    ("staging", "Move branch forward"),
    ("main", "Move branch forward"),
    ("tag", "Create tag"),
    ("push", "Upload"),
    ("cleanup", "Tidy up"),
];

fn renewed(mut definition: FlowDefinition, names: &[(&str, &str)]) -> FlowDefinition {
    for node in &mut definition.nodes {
        if let Some((_, name)) = names.iter().find(|(id, _)| *id == node.id) {
            node.label = (*name).to_owned();
        }
    }
    let positions = crate::flow_edit::arrange(&definition);
    for (node, position) in definition.nodes.iter_mut().zip(positions) {
        node.position = position;
    }
    definition
}

pub fn built_in_definition() -> FlowDefinition {
    renewed(first_built_in_definition(), &BUILTIN_STEP_NAMES)
}

pub fn release_definition() -> FlowDefinition {
    renewed(first_release_definition(), &RELEASE_STEP_NAMES)
}

fn first_built_in_definition() -> FlowDefinition {
    let nodes = [
        ("package", FlowNodeType::PackageReceived, "Package received", 0, 80),
        ("plan", FlowNodeType::AgentsPlan, "Plan tasks", 1, 80),
        ("implement", FlowNodeType::AgentsRun, "Run agents", 2, 80),
        ("review", FlowNodeType::AgentsReview, "Review", 3, 80),
        ("repair", FlowNodeType::ControlRetry, "Repair", 2, 300),
        ("attention", FlowNodeType::ControlAttention, "Needs attention", 4, 300),
        ("harvest", FlowNodeType::DeliveryHarvest, "Harvest", 3, 530),
        ("integrate", FlowNodeType::DeliveryIntegrate, "Gate & integrate", 4, 530),
        ("cleanup", FlowNodeType::DeliveryCleanup, "Cleanup", 5, 530),
    ]
    .into_iter()
    .map(|(id, kind, label, column, y)| FlowNode {
        id: id.to_owned(),
        kind,
        label: label.to_owned(),
        position: FlowPosition { x: BUILTIN_ORIGIN_X + column * BUILTIN_COLUMN_PITCH, y },
        settings: default_settings(kind, BUILTIN_MAX_PARALLEL_AGENTS),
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

fn first_release_definition() -> FlowDefinition {
    let steps = [
        ("fetch", FlowNodeType::ReleaseFetch, "Fetch", None),
        (
            "staging",
            FlowNodeType::ReleasePromote,
            "Promote to staging",
            Some(promotion(RELEASE_SOURCE_BRANCH, RELEASE_STAGE_BRANCH)),
        ),
        (
            "main",
            FlowNodeType::ReleasePromote,
            "Promote to main",
            Some(promotion(RELEASE_STAGE_BRANCH, RELEASE_BRANCH)),
        ),
        ("tag", FlowNodeType::ReleaseTag, "Create tag", None),
        ("push", FlowNodeType::ReleasePush, "Push", None),
    ];
    let mut nodes = vec![("package", FlowNodeType::PackageReceived, "Package received", None)];
    nodes.extend(steps);
    nodes.push(("cleanup", FlowNodeType::DeliveryCleanup, "Cleanup", None));
    let nodes: Vec<_> = nodes
        .into_iter()
        .zip(0..)
        .map(|((id, kind, label, release), column)| FlowNode {
            id: id.to_owned(),
            kind,
            label: label.to_owned(),
            position: FlowPosition { x: BUILTIN_ORIGIN_X + column * BUILTIN_COLUMN_PITCH, y: 80 },
            settings: match release {
                Some(release) => released(release),
                None => default_settings(kind, BUILTIN_MAX_PARALLEL_AGENTS),
            },
        })
        .collect();
    let edges = nodes
        .windows(2)
        .map(|pair| FlowEdge {
            from: pair[0].id.clone(),
            to: pair[1].id.clone(),
            outcome: outcomes(pair[0].kind).concat(),
        })
        .collect();
    FlowDefinition {
        version: FLOW_SCHEMA_VERSION,
        id: RELEASE_FLOW_ID.to_owned(),
        name: RELEASE_FLOW_NAME.to_owned(),
        limits: FlowLimits {
            max_parallel_agents: BUILTIN_MAX_PARALLEL_AGENTS,
            max_steps: BUILTIN_MAX_STEPS,
        },
        nodes,
        edges,
    }
}

pub fn is_included(id: &str) -> bool {
    id == BUILTIN_FLOW_ID || id == RELEASE_FLOW_ID
}

pub(crate) fn first_included_definition(id: &str) -> Option<FlowDefinition> {
    is_included(id).then(|| {
        if id == RELEASE_FLOW_ID { first_release_definition() } else { first_built_in_definition() }
    })
}

pub async fn ensure_builtin(sql: &store::SqlStore) -> Result<()> {
    ensure_stored(sql, first_built_in_definition(), built_in_definition()).await?;
    ensure_stored(sql, first_release_definition(), release_definition()).await
}

async fn ensure_stored(
    sql: &store::SqlStore,
    first: FlowDefinition,
    current: FlowDefinition,
) -> Result<()> {
    let record = match sql.get_flow(first.id.clone()).await {
        Ok(record) => record,
        Err(Error::Flow { reason: FlowRejection::NotFound }) => {
            match sql.create_flow(first.clone()).await {
                Ok(record) => {
                    sql.save_flow_version(record.summary.id, validate).await?;
                    sql.get_flow(first.id.clone()).await?
                }
                Err(Error::Flow { reason: FlowRejection::DuplicateId }) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    if record.summary.latest_version != BUILTIN_FIRST_VERSION {
        return Ok(());
    }
    let replacement = current.clone();
    let untouched = move |record: &FlowRecord| {
        record.summary.latest_version == BUILTIN_FIRST_VERSION
            && (record.draft == current
                || record.versions.iter().all(|version| version.definition == record.draft))
    };
    sql.publish_flow_version(replacement, untouched, validate).await?;
    Ok(())
}
