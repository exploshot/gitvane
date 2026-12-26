use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowLimits, FlowNode, FlowNodeType, FlowPosition,
};
use shared_types::release_flow::{FlowReleaseSettings, PromotionMode};
use workspace_runtime::flow_edit;
use workspace_runtime::flows::{
    MAX_FLOW_AGENTS, MAX_FLOW_POSITION, MAX_FLOW_RETRIES, MAX_FLOW_STEPS,
};

use super::node_canvas::{HALF, Point2};
use crate::copy;
use crate::theme;

const MAX_STEPS_INCREMENT: u32 = 10;
const MIN_STEPPER_VALUE: u32 = 1;

pub const FLOW_NODE_KINDS: [FlowNodeType; 14] = [
    FlowNodeType::PackageReceived,
    FlowNodeType::AgentsPlan,
    FlowNodeType::AgentsRun,
    FlowNodeType::AgentsReview,
    FlowNodeType::ControlRetry,
    FlowNodeType::ControlAttention,
    FlowNodeType::DeliveryHarvest,
    FlowNodeType::DeliveryIntegrate,
    FlowNodeType::DeliveryCleanup,
    FlowNodeType::ReleaseFetch,
    FlowNodeType::ReleasePromote,
    FlowNodeType::ReleaseTag,
    FlowNodeType::ReleasePush,
    FlowNodeType::ReleaseCommand,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseField {
    Remote,
    From,
    To,
    Branch,
    Command,
    Message,
    Timeout,
}

impl ReleaseField {
    pub const ALL: [Self; 7] = [
        Self::Remote,
        Self::From,
        Self::To,
        Self::Branch,
        Self::Command,
        Self::Message,
        Self::Timeout,
    ];

    pub fn value(self, settings: &FlowReleaseSettings) -> Option<String> {
        use FlowReleaseSettings as Settings;
        match (self, settings) {
            (
                Self::Remote,
                Settings::Fetch { remote }
                | Settings::Promote { remote, .. }
                | Settings::Push { remote },
            ) => Some(remote.clone()),
            (Self::From, Settings::Promote { from, .. }) => Some(from.clone()),
            (Self::To, Settings::Promote { to, .. }) => Some(to.clone()),
            (Self::Branch, Settings::Tag { branch, .. } | Settings::Command { branch, .. }) => {
                Some(branch.clone())
            }
            (Self::Command, Settings::Command { command, .. }) => Some(command.clone()),
            (Self::Message, Settings::Tag { message, .. }) => {
                Some(message.iter().cloned().collect())
            }
            (Self::Timeout, Settings::Command { timeout_secs, .. }) => {
                Some(timeout_secs.to_string())
            }
            _ => None,
        }
    }

    fn set(self, settings: &mut FlowReleaseSettings, value: &str) -> Result<()> {
        use FlowReleaseSettings as Settings;
        let slot = match (self, settings) {
            (
                Self::Remote,
                Settings::Fetch { remote }
                | Settings::Promote { remote, .. }
                | Settings::Push { remote },
            ) => remote,
            (Self::From, Settings::Promote { from, .. }) => from,
            (Self::To, Settings::Promote { to, .. }) => to,
            (Self::Branch, Settings::Tag { branch, .. } | Settings::Command { branch, .. }) => {
                branch
            }
            (Self::Command, Settings::Command { command, .. }) => command,
            (Self::Message, Settings::Tag { message, .. }) => {
                *message = (!value.trim().is_empty()).then(|| value.to_owned());
                return Ok(());
            }
            (Self::Timeout, Settings::Command { timeout_secs, .. }) => {
                *timeout_secs = value.trim().parse().map_err(|_| rejected_settings())?;
                return Ok(());
            }
            _ => return Err(rejected_settings()),
        };
        value.clone_into(slot);
        Ok(())
    }
}

pub fn set_release_text(
    definition: &mut FlowDefinition,
    id: &str,
    field: ReleaseField,
    value: &str,
) -> Result<()> {
    let mut settings = node(definition, id)?.settings.clone();
    let release = settings.release.as_mut().ok_or_else(rejected_settings)?;
    field.set(release, value)?;
    flow_edit::set_settings(definition, id, settings)
}

pub fn toggle_promotion_mode(definition: &mut FlowDefinition, id: &str) -> Result<()> {
    let mut settings = node(definition, id)?.settings.clone();
    let Some(FlowReleaseSettings::Promote { mode, .. }) = &mut settings.release else {
        return Err(rejected_settings());
    };
    *mode = match mode {
        PromotionMode::FastForwardOnly => PromotionMode::MergeCommit,
        PromotionMode::MergeCommit => PromotionMode::FastForwardOnly,
    };
    flow_edit::set_settings(definition, id, settings)
}

pub fn flow_kind_label(kind: FlowNodeType) -> &'static str {
    match kind {
        FlowNodeType::PackageReceived => copy::FLOW_KIND_PACKAGE_RECEIVED,
        FlowNodeType::AgentsPlan => copy::FLOW_KIND_PLAN,
        FlowNodeType::AgentsRun => copy::FLOW_KIND_RUN,
        FlowNodeType::AgentsReview => copy::FLOW_KIND_REVIEW,
        FlowNodeType::ControlRetry => copy::FLOW_KIND_RETRY,
        FlowNodeType::ControlAttention => copy::FLOW_KIND_ATTENTION,
        FlowNodeType::DeliveryHarvest => copy::FLOW_KIND_HARVEST,
        FlowNodeType::DeliveryIntegrate => copy::FLOW_KIND_INTEGRATE,
        FlowNodeType::DeliveryCleanup => copy::FLOW_KIND_CLEANUP,
        FlowNodeType::ReleaseFetch => copy::FLOW_KIND_RELEASE_FETCH,
        FlowNodeType::ReleasePromote => copy::FLOW_KIND_RELEASE_PROMOTE,
        FlowNodeType::ReleaseTag => copy::FLOW_KIND_RELEASE_TAG,
        FlowNodeType::ReleasePush => copy::FLOW_KIND_RELEASE_PUSH,
        FlowNodeType::ReleaseCommand => copy::FLOW_KIND_RELEASE_COMMAND,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowStepper {
    Concurrency,
    Attempts,
    MaxParallel,
    MaxSteps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepperState {
    pub value: Option<u32>,
    pub can_decrease: bool,
    pub can_increase: bool,
}

fn rejected_settings() -> Error {
    Error::Flow { reason: FlowRejection::Settings }
}

fn unknown_node() -> Error {
    Error::Flow { reason: FlowRejection::UnknownNode }
}

fn snapped_position(value: f32) -> i32 {
    let snapped = (value / theme::FLOW_GRID_PX).round() * theme::FLOW_GRID_PX;
    snapped.clamp(0.0, MAX_FLOW_POSITION as f32) as i32
}

fn shifted_position(origin: i32, delta: f32) -> i32 {
    if delta == 0.0 { origin } else { snapped_position(origin as f32 + delta) }
}

pub fn placed_position(center: Point2) -> FlowPosition {
    FlowPosition {
        x: snapped_position(center.0 - theme::FLOW_NODE_WIDTH_PX * HALF),
        y: snapped_position(center.1),
    }
}

pub fn moved_position(origin: &FlowPosition, delta: Point2) -> FlowPosition {
    FlowPosition { x: shifted_position(origin.x, delta.0), y: shifted_position(origin.y, delta.1) }
}

fn node_id(definition: &FlowDefinition, slot: usize) -> Result<String> {
    definition.nodes.get(slot).map(|node| node.id.clone()).ok_or_else(unknown_node)
}

fn node<'a>(definition: &'a FlowDefinition, id: &str) -> Result<&'a FlowNode> {
    definition.nodes.iter().find(|node| node.id == id).ok_or_else(unknown_node)
}

pub fn add_at(
    definition: &mut FlowDefinition,
    kind: FlowNodeType,
    center: Point2,
) -> Result<String> {
    flow_edit::add_node(definition, kind, flow_kind_label(kind), placed_position(center))
}

pub fn insert_copy(definition: &mut FlowDefinition, source: &FlowNode) -> Result<String> {
    let offset = (theme::FLOW_COPY_OFFSET_PX, theme::FLOW_COPY_OFFSET_PX);
    let position = moved_position(&source.position, offset);
    let id = flow_edit::add_node(definition, source.kind, &source.label, position)?;
    flow_edit::set_settings(definition, &id, source.settings.clone())?;
    Ok(id)
}

pub fn move_slot(
    definition: &mut FlowDefinition,
    slot: usize,
    position: FlowPosition,
) -> Result<()> {
    let id = node_id(definition, slot)?;
    flow_edit::move_node(definition, &id, position)
}

pub fn connect_slots(
    definition: &mut FlowDefinition,
    from: usize,
    outcome: &str,
    to: usize,
) -> Result<()> {
    let edge = FlowEdge {
        from: node_id(definition, from)?,
        outcome: outcome.to_owned(),
        to: node_id(definition, to)?,
    };
    flow_edit::connect(definition, edge)
}

pub fn set_role(definition: &mut FlowDefinition, id: &str, role: &str) -> Result<()> {
    let mut settings = node(definition, id)?.settings.clone();
    settings.role = Some(role.to_owned());
    flow_edit::set_settings(definition, id, settings)
}

pub fn set_provider(definition: &mut FlowDefinition, id: &str, provider: String) -> Result<()> {
    let mut settings = node(definition, id)?.settings.clone();
    settings.provider = Some(provider);
    flow_edit::set_settings(definition, id, settings)
}

fn bounds(stepper: FlowStepper, definition: &FlowDefinition) -> (u32, u32) {
    let min = match stepper {
        FlowStepper::MaxParallel => {
            match definition.nodes.iter().filter_map(|node| node.settings.concurrency).max() {
                Some(concurrency) => concurrency.max(MIN_STEPPER_VALUE),
                None => MIN_STEPPER_VALUE,
            }
        }
        FlowStepper::Concurrency | FlowStepper::Attempts | FlowStepper::MaxSteps => {
            MIN_STEPPER_VALUE
        }
    };
    let max = match stepper {
        FlowStepper::Concurrency => definition.limits.max_parallel_agents,
        FlowStepper::Attempts => MAX_FLOW_RETRIES,
        FlowStepper::MaxParallel => MAX_FLOW_AGENTS,
        FlowStepper::MaxSteps => MAX_FLOW_STEPS,
    };
    (min, max)
}

fn increment(stepper: FlowStepper) -> u32 {
    match stepper {
        FlowStepper::MaxSteps => MAX_STEPS_INCREMENT,
        FlowStepper::Concurrency | FlowStepper::Attempts | FlowStepper::MaxParallel => 1,
    }
}

fn value(
    stepper: FlowStepper,
    definition: &FlowDefinition,
    node: Option<&FlowNode>,
) -> Option<Option<u32>> {
    match stepper {
        FlowStepper::Concurrency => {
            let node = node?;
            match (node.settings.concurrency, node.kind) {
                (Some(concurrency), _) => Some(Some(concurrency)),
                (None, FlowNodeType::AgentsRun) => Some(None),
                (None, _) => None,
            }
        }
        FlowStepper::Attempts => node?.settings.max_attempts.map(Some),
        FlowStepper::MaxParallel => Some(Some(definition.limits.max_parallel_agents)),
        FlowStepper::MaxSteps => Some(Some(definition.limits.max_steps)),
    }
}

pub fn stepper_state(
    stepper: FlowStepper,
    definition: &FlowDefinition,
    node: Option<&FlowNode>,
) -> Option<StepperState> {
    let (min, max) = bounds(stepper, definition);
    Some(match value(stepper, definition, node)? {
        Some(value) => StepperState {
            value: Some(value),
            can_decrease: value > min,
            can_increase: value < max,
        },
        None => StepperState { value: None, can_decrease: false, can_increase: true },
    })
}

pub fn adjust(
    definition: &mut FlowDefinition,
    id: Option<&str>,
    stepper: FlowStepper,
    increase: bool,
) -> Result<()> {
    let selected = id.map(|id| node(definition, id)).transpose()?;
    let current = value(stepper, definition, selected).ok_or_else(unknown_node)?;
    let (min, max) = bounds(stepper, definition);
    let step = increment(stepper);
    let next = match (current, increase) {
        (Some(current), true) => current.saturating_add(step).min(max),
        (Some(current), false) => current.saturating_sub(step).max(min),
        (None, true) => min,
        (None, false) => return Err(rejected_settings()),
    };
    let limits = FlowLimits {
        max_parallel_agents: definition.limits.max_parallel_agents,
        max_steps: definition.limits.max_steps,
    };
    match (stepper, id) {
        (FlowStepper::MaxParallel, _) => {
            flow_edit::set_limits(definition, FlowLimits { max_parallel_agents: next, ..limits })
        }
        (FlowStepper::MaxSteps, _) => {
            flow_edit::set_limits(definition, FlowLimits { max_steps: next, ..limits })
        }
        (FlowStepper::Concurrency | FlowStepper::Attempts, Some(id)) => {
            let mut settings = node(definition, id)?.settings.clone();
            if stepper == FlowStepper::Concurrency {
                settings.concurrency = Some(next);
            } else {
                settings.max_attempts = Some(next);
            }
            flow_edit::set_settings(definition, id, settings)
        }
        (FlowStepper::Concurrency | FlowStepper::Attempts, None) => Err(unknown_node()),
    }
}
