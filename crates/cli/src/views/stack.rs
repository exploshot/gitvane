use crate::views::{render_table, sanitize};
use gitvane_core::remote_stacks::RemoteStackReadout;
use gitvane_core::stack_commands::{LiveRefState, StaleTip};
use gitvane_core::stack_land::{
    StackLandAction, StackLandApproval, StackLandReceipt, StackLandState,
};
use gitvane_core::stack_plan::{layer_bases, layer_faults, stack_name_fault, stack_order};
use gitvane_core::stack_provider_binding::StackProviderBindPreview;
use shared_types::provider::ProviderRequestState;
use shared_types::{
    Stack, StackBackupRestore, StackNodePreview, StackNodePreviewVerdict, StackOperation,
    StackOperationState, StackPreview, StackPreviewEdge, StackRestorePoint,
    StackRestorePointStatus, StackStepState, StackSubmissionAction, StackSubmissionPreview,
    StackSubmissionReceipt, WorktreeOverlapReport,
};
use std::collections::BTreeSet;
use store::{StackPlanDraft, StackPlanLayerSource};

const OVERLAP_TITLE: &str = "Worktree overlaps";
const OVERLAP_HEADERS: [&str; 3] = ["LEFT", "RIGHT", "PATH"];
const OVERLAP_UNAVAILABLE_TITLE: &str = "Unavailable worktrees";
const OVERLAP_UNAVAILABLE_HEADERS: [&str; 2] = ["WORKTREE", "REASON"];
const OVERLAP_TRUNCATED_TITLE: &str = "Truncated worktrees";
const OVERLAP_TRUNCATED_HEADERS: [&str; 3] = ["WORKTREE", "FILES", "PATHS"];

pub fn overlaps(report: &WorktreeOverlapReport) -> String {
    let rows = report
        .overlaps
        .iter()
        .map(|overlap| {
            [sanitize(&overlap.left_owner), sanitize(&overlap.right_owner), sanitize(&overlap.path)]
        })
        .collect();
    let mut text = render_table(OVERLAP_TITLE, OVERLAP_HEADERS, rows);
    if !report.unavailable.is_empty() {
        let unavailable = report
            .unavailable
            .iter()
            .map(|entry| [sanitize(&entry.owner), format!("{:?}", entry.reason)])
            .collect();
        text.push_str(&render_table(
            OVERLAP_UNAVAILABLE_TITLE,
            OVERLAP_UNAVAILABLE_HEADERS,
            unavailable,
        ));
    }
    if !report.truncated.is_empty() {
        let truncated = report
            .truncated
            .iter()
            .map(|entry| {
                [
                    sanitize(&entry.owner),
                    entry.files.to_string(),
                    entry.paths.iter().map(|path| sanitize(path)).collect::<Vec<_>>().join(", "),
                ]
            })
            .collect();
        text.push_str(&render_table(OVERLAP_TRUNCATED_TITLE, OVERLAP_TRUNCATED_HEADERS, truncated));
    }
    text
}

const LIST_TITLE: &str = "Stacks";
const LIST_REPOSITORY_UNAVAILABLE: &str = "Repository unavailable; showing saved stacks.\n";
const LIST_HEADERS: [&str; 4] = ["NAME", "ID", "TRUNK", "NODES"];
const UNNAMED_STACK: &str = "Unnamed stack";

pub fn list(stacks: &[Stack]) -> String {
    let rows = stacks
        .iter()
        .map(|stack| {
            [
                match stack.display_name.as_deref() {
                    Some(name) => sanitize(name),
                    None => UNNAMED_STACK.to_string(),
                },
                sanitize(stack.id.as_str()),
                sanitize(&stack.trunk_branch),
                stack.nodes.len().to_string(),
            ]
        })
        .collect();
    render_table(LIST_TITLE, LIST_HEADERS, rows)
}

pub fn list_unavailable() -> &'static str {
    LIST_REPOSITORY_UNAVAILABLE
}

const CANDIDATE_TITLE: &str = "Discovered candidates";
const CANDIDATE_HEADERS: [&str; 4] = ["ID", "TRUNK", "NODES", "OVERLAPS"];

pub fn list_candidates(candidates: &[shared_types::StackDiscoveryCandidate]) -> String {
    let rows = candidates
        .iter()
        .map(|candidate| {
            [
                sanitize(candidate.stack.id.as_str()),
                sanitize(&candidate.stack.trunk_branch),
                candidate.stack.nodes.len().to_string(),
                candidate
                    .overlapping_stack_ids
                    .iter()
                    .map(|id| sanitize(id.as_str()))
                    .collect::<Vec<_>>()
                    .join(", "),
            ]
        })
        .collect();
    render_table(CANDIDATE_TITLE, CANDIDATE_HEADERS, rows)
}

const REMOTE_CANDIDATE_TITLE: &str = "Remote-only stack candidates";
const REMOTE_CANDIDATE_HEADERS: [&str; 3] = ["TRUNK", "BRANCHES", "PULL REQUESTS"];
const REMOTE_CANDIDATE_GAP_PREFIX: &str = "remote-only candidates unavailable: ";

pub fn remote_candidates(readout: &RemoteStackReadout) -> String {
    let title = match &readout.remote_name {
        Some(remote) => format!("{REMOTE_CANDIDATE_TITLE} ({})", sanitize(remote)),
        None => REMOTE_CANDIDATE_TITLE.to_owned(),
    };
    let rows = readout
        .stacks
        .iter()
        .map(|stack| {
            [
                sanitize(&stack.trunk_branch),
                stack
                    .branches
                    .iter()
                    .map(|branch| sanitize(&branch.branch_name))
                    .collect::<Vec<_>>()
                    .join(", "),
                stack
                    .branches
                    .iter()
                    .map(|branch| format!("#{}", branch.number))
                    .collect::<Vec<_>>()
                    .join(", "),
            ]
        })
        .collect();
    let mut text = render_table(&title, REMOTE_CANDIDATE_HEADERS, rows);
    if let Some(gap) = &readout.gap {
        text.push_str(&format!("{REMOTE_CANDIDATE_GAP_PREFIX}{gap:?}\n"));
    }
    text
}

const LIST_REJECTIONS_TITLE: &str = "Rejected local stack candidates";
const LIST_REJECTIONS_HEADERS: [&str; 2] = ["BRANCHES", "REASON"];

pub fn list_rejections(rejected: &[shared_types::StackDiscoveryRejection]) -> String {
    let rows = rejected
        .iter()
        .map(|candidate| {
            [sanitize(&candidate.branch_names.join(", ")), sanitize(&candidate.reason)]
        })
        .collect();
    render_table(LIST_REJECTIONS_TITLE, LIST_REJECTIONS_HEADERS, rows)
}

const SHOW_TITLE_PREFIX: &str = "Stack ";
const SHOW_HEADERS: [&str; 2] = ["BRANCH", "TIP"];

const MISSING_REF_PREFIX: &str = "live ref is missing: ";
const STALE_TIP_PREFIX: &str = "stored tip differs from live ref: ";

pub fn show(stack: &Stack) -> String {
    let identity = match stack.display_name.as_deref() {
        Some(name) => format!("{} — {}", sanitize(name), sanitize(stack.id.as_str())),
        None => sanitize(stack.id.as_str()),
    };
    let title = format!("{SHOW_TITLE_PREFIX}{identity} (trunk {})", sanitize(&stack.trunk_branch));
    let rows = stack_order(&stack.nodes, &stack.edges)
        .into_iter()
        .map(|index| {
            let node = &stack.nodes[index];
            [sanitize(&node.branch_name), sanitize(&node.tip_oid)]
        })
        .collect();
    render_table(&title, SHOW_HEADERS, rows)
}

pub fn stale_lines(stale_tips: &[StaleTip]) -> String {
    stale_tips
        .iter()
        .map(|stale| {
            let prefix = match stale.live_ref {
                LiveRefState::Moved => STALE_TIP_PREFIX,
                LiveRefState::Missing => MISSING_REF_PREFIX,
            };
            format!(
                "{prefix}{} (stored {})\n",
                sanitize(&stale.branch_name),
                sanitize(&stale.stored_tip_oid)
            )
        })
        .collect()
}

pub fn create(stack: &Stack) -> String {
    format!("created stack {}\n", sanitize(stack.id.as_str()))
}

const PLAN_ABSENT: &str = "no stack plan draft\n";
const PLAN_DISCARDED: &str = "discarded stack plan draft\n";
const PLAN_NOT_DISCARDED: &str = "no stack plan draft to discard\n";
const PLAN_TITLE_PREFIX: &str = "Stack plan ";
const PLAN_HEADERS: [&str; 4] = ["ID", "BRANCH", "TITLE", "SOURCE"];
const PLAN_SHOW_HEADERS: [&str; 5] = ["ID", "BRANCH", "TITLE", "SOURCE", "BASE"];
const PLAN_SOURCE_EMPTY: &str = "empty";
const PLAN_VALID: &str = "validation: valid\n";
const PLAN_LAYER_PREFIX: &str = "layer ";
const PLAN_VALIDATION_PREFIX: &str = "validation: ";

pub fn plan(draft: Option<&StackPlanDraft>) -> String {
    let Some(draft) = draft else {
        return PLAN_ABSENT.to_owned();
    };
    let rows = draft
        .layers
        .iter()
        .map(|layer| {
            [
                layer.id.to_string(),
                sanitize(&layer.branch_name),
                sanitize(&layer.title),
                plan_source(&layer.source),
            ]
        })
        .collect();
    render_table(&plan_title(draft), PLAN_HEADERS, rows)
}

pub fn plan_show(
    draft: &StackPlanDraft,
    trunk: &str,
    branches: &[&str],
    owned: &BTreeSet<&str>,
) -> String {
    let rows = draft
        .layers
        .iter()
        .zip(layer_bases(trunk, &draft.layers))
        .map(|(layer, base)| {
            [
                layer.id.to_string(),
                sanitize(&layer.branch_name),
                sanitize(&layer.title),
                plan_source(&layer.source),
                sanitize(base),
            ]
        })
        .collect();
    let mut text = render_table(&plan_title(draft), PLAN_SHOW_HEADERS, rows);
    let layer_lines =
        layer_faults(&draft.layers, branches, owned).into_iter().enumerate().filter_map(
            |(number, fault)| fault.map(|f| format!("{PLAN_LAYER_PREFIX}{}: {f}", number + 1)),
        );
    let lines: Vec<String> = stack_name_fault(&draft.display_name)
        .map(|fault| fault.message().to_owned())
        .into_iter()
        .chain(layer_lines)
        .collect();
    if lines.is_empty() {
        text.push_str(PLAN_VALID);
    }
    text.extend(lines.iter().map(|line| format!("{PLAN_VALIDATION_PREFIX}{line}\n")));
    text
}

fn plan_title(draft: &StackPlanDraft) -> String {
    format!("{PLAN_TITLE_PREFIX}{}", sanitize(&draft.display_name))
}

pub fn plan_discarded(discarded: bool) -> String {
    let text = if discarded { PLAN_DISCARDED } else { PLAN_NOT_DISCARDED };
    text.to_owned()
}

fn plan_source(source: &StackPlanLayerSource) -> String {
    match source {
        StackPlanLayerSource::Existing { branch } => format!("existing {}", sanitize(branch)),
        StackPlanLayerSource::Commits { oids } => format!("{} commits", oids.len()),
        StackPlanLayerSource::Empty => PLAN_SOURCE_EMPTY.to_owned(),
    }
}

const BIND_PROVIDER_TITLE: &str = "Provider bindings";
const BIND_PROVIDER_HEADERS: [&str; 3] = ["BRANCH", "PR", "STATE"];

pub fn bind_provider_preview(preview: &StackProviderBindPreview, token: &str) -> String {
    let rows = preview
        .bound
        .nodes
        .iter()
        .filter_map(|node| {
            node.provider_binding.as_ref().map(|binding| {
                [
                    sanitize(&node.branch_name),
                    binding.change_request_number.to_string(),
                    format!("{:?}", binding.state).to_lowercase(),
                ]
            })
        })
        .collect();
    format!(
        "{}\nConfirmation token: {}\n",
        render_table(BIND_PROVIDER_TITLE, BIND_PROVIDER_HEADERS, rows),
        sanitize(token)
    )
}

pub fn bind_provider(stack: &Stack) -> String {
    format!(
        "bound {} provider pull request(s) for stack {}\n",
        stack.nodes.len(),
        sanitize(stack.id.as_str())
    )
}

pub fn delete(stack_id: &str) -> String {
    format!("deleted stack {}\n", sanitize(stack_id))
}

const PREVIEW_TITLE: &str = "Restack preview";
const BEFORE_TITLE: &str = "Current topology";
const VERDICTS_TITLE: &str = "Node verdicts";
const PREVIEW_HEADERS: [&str; 3] = ["CHILD", "PARENT", "PRIMARY"];
const BEFORE_HEADERS: [&str; 4] = ["CHILD", "PARENT", "PRIMARY", "CURRENT TIP"];
const VERDICT_HEADERS: [&str; 2] = ["BRANCH", "VERDICT"];

fn topology(title: &str, edges: &[StackPreviewEdge]) -> String {
    let rows = edges
        .iter()
        .map(|edge| {
            [sanitize(&edge.child_branch), sanitize(&edge.parent_branch), edge.primary.to_string()]
        })
        .collect();
    render_table(title, PREVIEW_HEADERS, rows)
}

fn current_topology(edges: &[StackPreviewEdge]) -> String {
    let rows = edges
        .iter()
        .map(|edge| {
            let tip = match &edge.child_oid {
                Some(oid) => sanitize(oid),
                None => "unavailable".to_owned(),
            };
            [
                sanitize(&edge.child_branch),
                sanitize(&edge.parent_branch),
                edge.primary.to_string(),
                tip,
            ]
        })
        .collect();
    render_table(BEFORE_TITLE, BEFORE_HEADERS, rows)
}

fn verdict_label(verdict: StackNodePreviewVerdict) -> &'static str {
    match verdict {
        StackNodePreviewVerdict::Unchanged => "unchanged",
        StackNodePreviewVerdict::Clean => "clean",
        StackNodePreviewVerdict::AutoResolved => "auto resolved",
        StackNodePreviewVerdict::NeedsResolution => "needs resolution",
        StackNodePreviewVerdict::JoinTreeDiverged => "join tree diverged",
        StackNodePreviewVerdict::BlockedByUpstreamConflict => "blocked by upstream conflict",
    }
}

pub fn preview(preview: &StackPreview, show_before: bool, show_verdicts: bool) -> String {
    let mut text = String::new();
    if show_before {
        text.push_str(&current_topology(&preview.before_edges));
    }
    text.push_str(&topology(PREVIEW_TITLE, &preview.after_edges));
    for branch_name in &preview.leaving_branches {
        text.push_str(&leaving(branch_name));
        text.push('\n');
    }
    if let Some(sentence) = preview.signatures.sentence() {
        text.push_str(&sentence);
        text.push('\n');
    }
    if show_verdicts {
        let rows = preview
            .nodes
            .iter()
            .map(|node| [sanitize(&node.branch_name), verdict_label(node.verdict).to_owned()])
            .collect();
        text.push_str(&render_table(VERDICTS_TITLE, VERDICT_HEADERS, rows));
    }
    for node in preview.nodes.iter().filter(|node| !node.conflicted_paths.is_empty()) {
        text.push_str(&conflicts(node));
    }
    text
}

fn conflicts(node: &StackNodePreview) -> String {
    let mut text = format!("{}{CONFLICTS_SUFFIX}\n", sanitize(&node.branch_name));
    for path in &node.conflicted_paths {
        text.push_str(&format!("  {}\n", sanitize(path)));
    }
    if node.more_conflicted_paths > 0 {
        text.push_str(&format!("  and {} more\n", node.more_conflicted_paths));
    }
    text
}

pub fn leaving(branch_name: &str) -> String {
    format!("{}{LEAVES_SUFFIX}", sanitize(branch_name))
}

fn state_label(state: &StackOperationState) -> String {
    match state {
        StackOperationState::Planned => "planned".to_owned(),
        StackOperationState::Running => "running".to_owned(),
        StackOperationState::Paused { pauses } => format!("paused ({} pause(s))", pauses.len()),
        StackOperationState::Completed => "completed".to_owned(),
        StackOperationState::Aborted => "aborted".to_owned(),
        StackOperationState::Failed { detail } => format!("failed: {}", sanitize(detail)),
    }
}

pub fn operation(operation: &StackOperation) -> String {
    format!(
        "operation {} for stack {}: {}\n",
        sanitize(operation.id.as_str()),
        sanitize(operation.stack_id.as_str()),
        state_label(&operation.state)
    )
}

const RECOVERED_APPLIED: &str = "recovered: applied";
const RECOVERY_NOT_APPLIED: &str = "not applied";
const RECOVERY_DIVERGED: &str = "diverged";
const RECOVERY_FAILED: &str = "failed";
const RECOVERY_UNRESOLVED: &str = "recovery unresolved";

pub fn submission_recovery(operation: &StackOperation, outcome: StackStepState) -> String {
    let label = match outcome {
        StackStepState::Applied => RECOVERED_APPLIED,
        StackStepState::NotApplied => RECOVERY_NOT_APPLIED,
        StackStepState::Diverged => RECOVERY_DIVERGED,
        StackStepState::Failed => RECOVERY_FAILED,
        _ => RECOVERY_UNRESOLVED,
    };
    format!(
        "operation {} for stack {}: {label}\n",
        sanitize(operation.id.as_str()),
        sanitize(operation.stack_id.as_str())
    )
}

const RESTORE_POINTS_TITLE: &str = "Restore points";
const RESTORE_POINTS_HEADERS: [&str; 2] = ["OPERATION", "STATUS"];

fn restore_point_status_label(status: &StackRestorePointStatus) -> String {
    match status {
        StackRestorePointStatus::Restorable => "restorable".to_owned(),
        StackRestorePointStatus::Refused { reason } => format!("refused: {reason:?}"),
    }
}

pub fn restore_points(points: &[StackRestorePoint]) -> String {
    let rows = points
        .iter()
        .map(|point| {
            [sanitize(point.operation_id.as_str()), restore_point_status_label(&point.status)]
        })
        .collect();
    render_table(RESTORE_POINTS_TITLE, RESTORE_POINTS_HEADERS, rows)
}

pub fn restore(restore: &StackBackupRestore) -> String {
    format!(
        "restored {} ref(s) for operation {}\n",
        restore.restored_refs.len(),
        sanitize(restore.operation_id.as_str())
    )
}

const SUBMISSION_TITLE: &str = "Stack submission preview";
const SUBMISSION_HEADERS: [&str; 3] = ["ORDER", "BRANCH", "ACTION"];
const CONFIRMATION_PREFIX: &str = "Confirmation token: ";

pub fn submission_preview(preview: &StackSubmissionPreview, token: &str) -> String {
    let rows = preview
        .planned_actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let (branch, description) = match action {
                StackSubmissionAction::LeasePush { layer, .. } => {
                    (layer.branch_name.clone(), "push branch".to_owned())
                }
                StackSubmissionAction::CreateChangeRequest {
                    branch_name, target_branch, ..
                } => (
                    branch_name.clone(),
                    format!("create pull request to {}", sanitize(target_branch)),
                ),
                StackSubmissionAction::RetargetBase { branch_name, projected_base, .. } => (
                    branch_name.clone(),
                    format!("update base to {}", sanitize(&projected_base.target_branch)),
                ),
                StackSubmissionAction::UnstackPullRequest { branch_name, .. } => {
                    (branch_name.clone(), "remove from provider stack".to_owned())
                }
                StackSubmissionAction::AddToNativeStack { branch_name, .. } => {
                    (branch_name.clone(), "add to provider stack".to_owned())
                }
                StackSubmissionAction::CreateNativeStack { projected_chain, .. } => (
                    projected_chain.bottom_to_top_branches.join(", "),
                    "create provider stack".to_owned(),
                ),
            };
            [(index + 1).to_string(), sanitize(&branch), description]
        })
        .collect();
    format!(
        "{}\n{CONFIRMATION_PREFIX}{}\n",
        render_table(SUBMISSION_TITLE, SUBMISSION_HEADERS, rows),
        sanitize(token)
    )
}

pub fn submission_receipt(receipt: &StackSubmissionReceipt) -> String {
    format!("submitted stack operation {}\n", sanitize(receipt.operation_id.as_str()))
}

const CONFLICTS_SUFFIX: &str = " conflicts in:";
const LEAVES_SUFFIX: &str = " is merged and leaves the stack";
const LAND_TITLE: &str = "Stack land preview";
const LAND_HEADERS: [&str; 4] = ["ORDER", "PR", "HEAD", "CURRENT BASE"];
const LAND_QUEUE_NOTE: &str = "The trunk requires a merge queue. Confirming, and each later \
    land-recover, handles one layer from the bottom: it leaves the native stack, moves the pull \
    request's base onto the trunk and adds it to the queue, which merges it. \
    `gv pr dequeue` takes a queued pull request out again and so stops the landing.";
const LAND_RESULT_TITLE: &str = "Stack land result";
const LAND_RESULT_HEADERS: [&str; 3] = ["BRANCH", "PR", "STATE"];

pub fn land_preview(approval: &StackLandApproval, stop: Option<&str>, token: &str) -> String {
    let preview = &approval.preview;
    let rows = preview
        .requests_bottom_to_top
        .iter()
        .filter(|request| request.state == ProviderRequestState::Open)
        .enumerate()
        .map(|(index, request)| {
            [
                (index + 1).to_string(),
                request.binding.change_request_number.to_string(),
                sanitize(&request.branch_name),
                sanitize(&request.current_base),
            ]
        })
        .collect();
    let mut text = render_table(LAND_TITLE, LAND_HEADERS, rows);
    if preview.merge_queue {
        text.push_str(&format!("\n{LAND_QUEUE_NOTE}"));
    }
    if let Some(number) = approval.queued {
        text.push_str(&format!(
            "\nA landing is under way: #{number} is already in the merge queue, and confirming \
             carries on from it."
        ));
    }
    for write in &approval.writes {
        let action = match write.action {
            StackLandAction::Unstack => "leaves the native stack",
            StackLandAction::Retarget => "moves its base to the trunk",
            StackLandAction::Enqueue => "joins the merge queue",
            StackLandAction::Close => "is closed",
        };
        let when = if write.later { " (after the layer below is merged)" } else { "" };
        text.push_str(&format!("\n#{} {action}{when}", write.change_request_number));
    }
    if let Some(stop) = stop {
        text.push_str(&format!("\nThen it stops: {}", sanitize(stop)));
    }
    format!("{text}\n{CONFIRMATION_PREFIX}{}\n", sanitize(token))
}

pub fn land_receipt(receipt: &StackLandReceipt, recovery_token: Option<&str>) -> String {
    let rows = receipt
        .results_bottom_to_top
        .iter()
        .map(|result| {
            let state = match result.state {
                StackLandState::Merged => "merged".to_owned(),
                StackLandState::Closed => "closed".to_owned(),
                StackLandState::NotMerged => "not merged".to_owned(),
                StackLandState::Uncertain => "uncertain".to_owned(),
                StackLandState::Pending => "not attempted".to_owned(),
                StackLandState::Stopped => "stopped".to_owned(),
                StackLandState::Queued if result.settling => {
                    "merged by the queue, waiting for the provider".to_owned()
                }
                StackLandState::Queued => match result.queue_position {
                    Some(position) => format!("in merge queue at {position}"),
                    None => "added to merge queue".to_owned(),
                },
            };
            [sanitize(&result.branch_name), result.change_request_number.to_string(), state]
        })
        .collect();
    let mut text = render_table(LAND_RESULT_TITLE, LAND_RESULT_HEADERS, rows);
    if let Some(failure) = &receipt.failure {
        text.push_str(&format!("Recover with land-recover: {}\n", sanitize(failure)));
    } else if receipt.recoverable {
        text.push_str("Some pull requests are not merged; land-recover reads them again and, with a merge queue, queues the next layer.\n");
    }
    if let Some(token) = recovery_token {
        text.push_str(&format!("Recovery token: {}\n", sanitize(token)));
    }
    text
}
