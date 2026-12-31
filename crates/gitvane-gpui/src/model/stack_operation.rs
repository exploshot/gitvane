use crate::symbols;
use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ConflictAgentProposal, ConflictResolution, ConflictResolutionChoice, StackOperation,
    StackPause, StackResolutionTier, StackStepAction, StackStepState,
};
use texts::Caption;

use crate::copy;
use crate::model::short_oid;
use crate::model::stack::{StackAction, StackEntry, paused_pauses};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgentLane {
    #[default]
    Unknown,
    Withheld,
    Offered,
}

#[derive(Debug, Clone)]
pub struct AgentTrack {
    pub operation_id: String,
    pub branch_name: String,
    pub run_id: AgentRunId,
    pub proposal: Option<ConflictAgentProposal>,
}

fn resolution_line(resolution: &ConflictResolution) -> String {
    match &resolution.choice {
        ConflictResolutionChoice::Ours => {
            copy::stack_agent_resolution(&resolution.path, copy::STACK_AGENT_OURS.as_str())
        }
        ConflictResolutionChoice::Theirs => {
            copy::stack_agent_resolution(&resolution.path, copy::STACK_AGENT_THEIRS.as_str())
        }
        ConflictResolutionChoice::Merged { content } => {
            copy::stack_agent_merged(&resolution.path, content.len())
        }
    }
}

pub fn agent_entries(lane: AgentLane, track: Option<&AgentTrack>) -> Vec<StackEntry> {
    let entry = |detail: String, actions: Vec<(StackAction, &'static str)>| StackEntry {
        label: copy::STACK_CONFLICT_AGENT_ENTRY.to_owned(),
        detail,
        actions,
    };
    match (track, lane) {
        (Some(AgentTrack { proposal: Some(proposal), .. }), _) => vec![StackEntry {
            label: copy::STACK_AGENT_PROPOSAL.to_owned(),
            detail: proposal
                .resolutions
                .iter()
                .map(resolution_line)
                .collect::<Vec<_>>()
                .join(symbols::DOT_SEPARATOR),
            actions: vec![
                (StackAction::AcceptAgentProposal, copy::STACK_ACTION_ACCEPT_PROPOSAL.as_str()),
                (StackAction::RejectAgentProposal, copy::STACK_ACTION_REJECT_PROPOSAL.as_str()),
            ],
        }],
        (Some(_), _) => vec![entry(copy::STACK_CONFLICT_AGENT_RUNNING.to_owned(), Vec::new())],
        (None, AgentLane::Offered) => vec![entry(
            String::new(),
            vec![(StackAction::ResolveWithAgent, copy::STACK_ACTION_RESOLVE_WITH_AGENT.as_str())],
        )],
        (None, AgentLane::Withheld) => {
            vec![entry(copy::STACK_CONFLICT_AGENT_UNAVAILABLE.to_owned(), Vec::new())]
        }
        (None, AgentLane::Unknown) => Vec::new(),
    }
}

pub fn selected_pause<'a>(
    operation: &'a StackOperation,
    choice: Option<&(String, String)>,
) -> Option<&'a StackPause> {
    let pauses = paused_pauses(operation);
    match choice {
        Some((id, branch)) if id == operation.id.as_str() => {
            pauses.iter().find(|pause| pause.branch_name == *branch)
        }
        _ => pauses.first(),
    }
}

pub fn pause_entries(
    operation: &StackOperation,
    choice: Option<&(String, String)>,
) -> Vec<StackEntry> {
    let pauses = paused_pauses(operation);
    if pauses.len() < 2 {
        return Vec::new();
    }
    let selected = selected_pause(operation, choice).map(|pause| &pause.branch_name);
    pauses
        .iter()
        .enumerate()
        .map(|(index, pause)| {
            let mark = if selected == Some(&pause.branch_name) {
                symbols::STACK_PAUSE_SELECTED_MARK
            } else {
                ""
            };
            StackEntry {
                label: format!("{mark}{}", pause.branch_name),
                detail: super::stack::pause_reason_label(pause.reason).to_owned(),
                actions: vec![(
                    StackAction::SelectPause(index),
                    copy::STACK_ACTION_SELECT_PAUSE.as_str(),
                )],
            }
        })
        .collect()
}

fn path_entry(label: impl Into<Caption>, paths: &[String]) -> Option<StackEntry> {
    let label: Caption = label.into();
    (!paths.is_empty()).then(|| StackEntry {
        label: label.to_owned(),
        detail: paths.join(symbols::LIST_SEPARATOR),
        actions: Vec::new(),
    })
}

pub fn pause_detail(
    operation: &StackOperation,
    pause: &StackPause,
    reparent_offered: bool,
) -> Vec<StackEntry> {
    let mut entries = vec![StackEntry {
        label: copy::STACK_PAUSE_WORKTREE.to_owned(),
        detail: pause.worktree_path.clone(),
        actions: vec![(StackAction::OpenResolver, copy::STACK_ACTION_RESOLVE.as_str())],
    }];
    entries.extend(path_entry(copy::STACK_PAUSE_CONFLICTED.as_str(), &pause.conflicted_paths));
    entries.extend(path_entry(copy::STACK_PAUSE_DIVERGED.as_str(), &pause.diverged_paths).map(
        |mut entry| {
            entry.detail = copy::stack_pause_diverged_detail(&entry.detail);
            entry
        },
    ));
    entries.extend(path_entry(copy::STACK_PAUSE_BLOCKED.as_str(), &pause.blocked_descendants));
    let decline = operation
        .merge_base_collapses
        .iter()
        .find(|entry| entry.branch_name == pause.branch_name)
        .and_then(|entry| {
            copy::stack_anchor_decline(
                entry.collapse.anchor_verdict,
                &short_oid(&entry.collapse.graph_merge_base_oid),
            )
        });
    if let Some(explanation) = decline {
        let next = if reparent_offered {
            copy::STACK_ANCHOR_REPARENT_NEXT.as_str()
        } else {
            copy::STACK_ANCHOR_NO_REPARENT.as_str()
        };
        let actions = if reparent_offered {
            vec![(StackAction::ReparentUpstream, copy::STACK_ACTION_REPARENT.as_str())]
        } else {
            Vec::new()
        };
        entries.push(StackEntry {
            label: copy::STACK_ANCHOR_DECLINE.to_owned(),
            detail: copy::stack_anchor_next(&explanation, next),
            actions,
        });
    }
    entries
}

pub fn tier_label(tier: StackResolutionTier) -> ::texts::Text {
    match tier {
        StackResolutionTier::CherryPick => copy::STACK_TIER_REPLAYED,
        StackResolutionTier::SyntheticAnchor => copy::STACK_TIER_AUTO_RESOLVED,
        StackResolutionTier::Structural => copy::STACK_TIER_STRUCTURAL,
    }
}

fn step_state_label(state: StackStepState) -> ::texts::Text {
    match state {
        StackStepState::Pending => copy::STACK_STEP_PENDING,
        StackStepState::Dispatching => copy::STACK_STEP_DISPATCHING,
        StackStepState::Applied => copy::STACK_STEP_APPLIED,
        StackStepState::NotApplied => copy::STACK_STEP_NOT_APPLIED,
        StackStepState::Diverged => copy::STACK_STEP_DIVERGED,
        StackStepState::Failed => copy::STACK_OPERATION_FAILED,
        StackStepState::Uncertain => copy::STACK_STEP_UNCERTAIN,
        StackStepState::RolledBack => copy::STACK_STEP_ROLLED_BACK,
        StackStepState::Skipped => copy::STACK_STEP_SKIPPED,
    }
}

fn step_action_label(action: &StackStepAction) -> ::texts::Text {
    match action {
        StackStepAction::RefUpdate { .. } => copy::STACK_STEP_REF_UPDATE,
        StackStepAction::Push { .. } => copy::STACK_STEP_PUSH,
        StackStepAction::RetargetBase { .. } => copy::STACK_STEP_RETARGET_BASE,
        StackStepAction::RecordImport { .. } => copy::STACK_STEP_RECORD_IMPORT,
        StackStepAction::LeasePush { .. } => copy::STACK_STEP_LEASE_PUSH,
        StackStepAction::CreateChangeRequest { .. } => copy::STACK_STEP_CREATE_PR,
        StackStepAction::SubmissionRetargetBase { .. } => copy::STACK_STEP_RETARGET_PR_BASE,
        StackStepAction::UnstackPullRequest { .. } => copy::STACK_STEP_UNSTACK_PR,
        StackStepAction::AddToNativeStack { .. } => copy::STACK_STEP_ADD_NATIVE,
        StackStepAction::CreateNativeStack { .. } => copy::STACK_STEP_CREATE_NATIVE,
    }
}

pub fn step_entries(operation: &StackOperation) -> Vec<StackEntry> {
    operation
        .steps
        .iter()
        .map(|step| {
            let state = if git_engine::stack_step_excluded_from_restack(&operation.id, step) {
                copy::STACK_STEP_OUTSIDE_SUBTREE
            } else {
                step_state_label(step.state)
            };
            let mut parts = vec![step_action_label(&step.action).to_owned(), state.to_owned()];
            parts.extend(step.resolution.map(|tier| tier_label(tier).to_owned()));
            StackEntry {
                label: format!("{} {}", step.ordinal + 1, step.branch_name),
                detail: parts.join(symbols::DOT_SEPARATOR),
                actions: Vec::new(),
            }
        })
        .collect()
}
