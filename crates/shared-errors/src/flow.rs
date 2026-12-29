#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlowRejection {
    #[error("flow schema version is unsupported")]
    Version,
    #[error("release steps and agent steps cannot be in one flow")]
    ReleaseMixed,
    #[error("releases run only for a repository on this computer, from an approved list")]
    ReleaseNotAvailableHere,
    #[error("flow id or name is invalid")]
    Identity,
    #[error("flow limits are outside supported bounds")]
    Limits,
    #[error("flow node or edge count exceeds the limit")]
    Size,
    #[error("flow node id is invalid or duplicated")]
    NodeId,
    #[error("flow node label or position is invalid")]
    NodeShape,
    #[error("flow node settings are invalid")]
    Settings,
    #[error(
        "flow step agent is unknown; choose auto, codex, claude, antigravity, a gpt- or claude- model, or account:ID"
    )]
    UnknownAgent,
    #[error("flow requires exactly one package trigger")]
    Trigger,
    #[error("flow requires at least one agent worker")]
    Worker,
    #[error("flow edge refers to an unknown node")]
    UnknownNode,
    #[error("flow edge uses an unknown outcome")]
    UnknownOutcome,
    #[error("flow outcome has duplicate edges")]
    DuplicateOutcome,
    #[error("flow outcome is not connected")]
    UnwiredOutcome,
    #[error("flow contains an unreachable node")]
    Unreachable,
    #[error("flow contains a cycle without a retry node")]
    UnboundedCycle,
    #[error("flow YAML is invalid or exceeds the size limit")]
    Yaml,
    #[error("flow YAML is invalid at line {line}, column {column}")]
    YamlSyntax { line: u64, column: u64 },
    #[error("flow id randomness is unavailable")]
    IdUnavailable,
    #[error("flow file could not be read")]
    FileUnreadable,
    #[error("flow simulation outcome selection is invalid")]
    SimulationChoice,
    #[error("flow simulation exceeded its step limit")]
    SimulationLimit,
    #[error("flow was not found")]
    NotFound,
    #[error("the flow draft changed since it was read")]
    DraftChanged,
    #[error("flow version was not found")]
    VersionNotFound,
    #[error("flow id already exists")]
    DuplicateId,
    #[error("flow package is invalid")]
    Package,
    #[error("flow execution was not found")]
    ExecutionNotFound,
    #[error("flow execution checkpoint is unavailable")]
    Checkpoint,
    #[error("flow execution changed")]
    ExecutionChanged,
    #[error("flow execution resource is unavailable")]
    ExecutionUnavailable,
    #[error("flow agent run {run_id} failed: {failure}")]
    AgentRunFailed { run_id: String, failure: String },
}
