use git_engine::STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX;
use shared_types::{
    StackOperation, StackOperationStep, StackPause, StackResolutionTier, StackStepAction,
    StackStepState,
};

use crate::copy;
use crate::model::short_oid;
use crate::model::stack::{StackAction, StackEntry};

const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";

pub fn selected_pause(pauses: &[StackPause], choice: usize) -> Option<&StackPause> {
    pauses.get(choice).or_else(|| pauses.first())
}

pub fn pause_entries(pauses: &[StackPause], choice: usize) -> Vec<StackEntry> {
    if pauses.len() < 2 {
        return Vec::new();
    }
    let selected = selected_pause(pauses, choice).map(|pause| &pause.branch_name);
    pauses
        .iter()
        .enumerate()
        .map(|(index, pause)| {
            let mark = if selected == Some(&pause.branch_name) {
                copy::STACK_PAUSE_SELECTED_MARK
            } else {
                ""
            };
            StackEntry {
                label: format!("{mark}{}", pause.branch_name),
                detail: super::stack::pause_reason_label(pause.reason).to_owned(),
                actions: vec![(StackAction::SelectPause(index), copy::STACK_ACTION_SELECT_PAUSE)],
            }
        })
        .collect()
}

fn path_entry(label: &'static str, paths: &[String]) -> Option<StackEntry> {
    (!paths.is_empty()).then(|| StackEntry {
        label: label.to_owned(),
        detail: paths.join(copy::STACK_BRANCH_SEPARATOR),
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
        actions: Vec::new(),
    }];
    entries.extend(path_entry(copy::STACK_PAUSE_CONFLICTED, &pause.conflicted_paths));
    entries.extend(path_entry(copy::STACK_PAUSE_DIVERGED, &pause.diverged_paths));
    entries.extend(path_entry(copy::STACK_PAUSE_BLOCKED, &pause.blocked_descendants));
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
            copy::STACK_ANCHOR_REPARENT_NEXT
        } else {
            copy::STACK_ANCHOR_NO_REPARENT
        };
        let actions = if reparent_offered {
            vec![(StackAction::ReparentUpstream, copy::STACK_ACTION_REPARENT)]
        } else {
            Vec::new()
        };
        entries.push(StackEntry {
            label: copy::STACK_ANCHOR_DECLINE.to_owned(),
            detail: format!("{explanation} {next}"),
            actions,
        });
    }
    entries
}

fn scope_excluded(operation: &StackOperation, step: &StackOperationStep) -> bool {
    match &step.action {
        StackStepAction::RefUpdate { ref_name, expected_oid, new_oid, backup_ref } => {
            step.state == StackStepState::Skipped
                && expected_oid == new_oid
                && *ref_name == format!("{LOCAL_BRANCH_REF_PREFIX}{}", step.branch_name)
                && *backup_ref
                    == format!(
                        "{STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX}{}/{}",
                        operation.id.as_str(),
                        step.branch_name
                    )
        }
        _ => false,
    }
}

fn tier_label(tier: StackResolutionTier) -> &'static str {
    match tier {
        StackResolutionTier::CherryPick => copy::STACK_TIER_REPLAYED,
        StackResolutionTier::SyntheticAnchor => copy::STACK_TIER_AUTO_RESOLVED,
        StackResolutionTier::Structural => copy::STACK_TIER_STRUCTURAL,
    }
}

fn step_state_label(state: StackStepState) -> &'static str {
    match state {
        StackStepState::Pending => copy::STACK_STEP_PENDING,
        StackStepState::Dispatching => copy::STACK_STEP_DISPATCHING,
        StackStepState::Applied => copy::STACK_STEP_APPLIED,
        StackStepState::NotApplied => copy::STACK_STEP_NOT_APPLIED,
        StackStepState::Diverged => copy::STACK_STEP_DIVERGED,
        StackStepState::Failed => copy::STACK_STEP_FAILED,
        StackStepState::Uncertain => copy::STACK_STEP_UNCERTAIN,
        StackStepState::RolledBack => copy::STACK_STEP_ROLLED_BACK,
        StackStepState::Skipped => copy::STACK_STEP_SKIPPED,
    }
}

fn step_action_label(action: &StackStepAction) -> &'static str {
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
            let state = if scope_excluded(operation, step) {
                copy::STACK_STEP_OUTSIDE_SUBTREE
            } else {
                step_state_label(step.state)
            };
            let mut parts = vec![step_action_label(&step.action).to_owned(), state.to_owned()];
            parts.extend(step.resolution.map(|tier| tier_label(tier).to_owned()));
            StackEntry {
                label: format!("{} {}", step.ordinal + 1, step.branch_name),
                detail: parts.join(copy::STACK_DETAIL_SEPARATOR),
                actions: Vec::new(),
            }
        })
        .collect()
}
