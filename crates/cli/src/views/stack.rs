use crate::copy;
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

pub fn overlaps(report: &WorktreeOverlapReport) -> String {
    let rows = report
        .overlaps
        .iter()
        .map(|overlap| {
            [sanitize(&overlap.left_owner), sanitize(&overlap.right_owner), sanitize(&overlap.path)]
        })
        .collect();
    let mut text = render_table(
        &copy::STACK_OVERLAPS_TITLE,
        [
            copy::STACK_HEADER_LEFT.as_str(),
            copy::STACK_HEADER_RIGHT.as_str(),
            copy::STACK_HEADER_PATH.as_str(),
        ],
        rows,
    );
    if !report.unavailable.is_empty() {
        let unavailable = report
            .unavailable
            .iter()
            .map(|entry| [sanitize(&entry.owner), format!("{:?}", entry.reason)])
            .collect();
        text.push_str(&render_table(
            &copy::STACK_OVERLAPS_UNAVAILABLE,
            [copy::STACK_HEADER_WORKTREE.as_str(), copy::STACK_HEADER_REASON.as_str()],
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
        text.push_str(&render_table(
            &copy::STACK_OVERLAPS_TRUNCATED,
            [
                copy::STACK_HEADER_WORKTREE.as_str(),
                copy::STACK_HEADER_FILES.as_str(),
                copy::STACK_HEADER_PATHS.as_str(),
            ],
            truncated,
        ));
    }
    text
}

pub fn list(stacks: &[Stack]) -> String {
    let rows = stacks
        .iter()
        .map(|stack| {
            [
                match stack.display_name.as_deref() {
                    Some(name) => sanitize(name),
                    None => copy::STACK_UNNAMED.to_owned(),
                },
                sanitize(stack.id.as_str()),
                sanitize(&stack.trunk_branch),
                stack.nodes.len().to_string(),
            ]
        })
        .collect();
    render_table(
        &copy::STACK_LIST_TITLE,
        [
            copy::STACK_HEADER_NAME.as_str(),
            copy::STACK_HEADER_ID.as_str(),
            copy::STACK_HEADER_TRUNK.as_str(),
            copy::STACK_HEADER_NODES.as_str(),
        ],
        rows,
    )
}

pub fn list_unavailable() -> String {
    format!("{}\n", copy::STACK_LIST_REPOSITORY_UNAVAILABLE)
}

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
    render_table(
        &copy::STACK_CANDIDATES_TITLE,
        [
            copy::STACK_HEADER_ID.as_str(),
            copy::STACK_HEADER_TRUNK.as_str(),
            copy::STACK_HEADER_NODES.as_str(),
            copy::STACK_HEADER_OVERLAPS.as_str(),
        ],
        rows,
    )
}

pub fn remote_candidates(readout: &RemoteStackReadout) -> String {
    let title = match &readout.remote_name {
        Some(remote) => {
            format!("{} ({})", copy::STACK_REMOTE_CANDIDATES_TITLE, sanitize(remote))
        }
        None => copy::STACK_REMOTE_CANDIDATES_TITLE.to_owned(),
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
    let mut text = render_table(
        &title,
        [
            copy::STACK_HEADER_TRUNK.as_str(),
            copy::STACK_HEADER_BRANCHES.as_str(),
            copy::STACK_HEADER_PULL_REQUESTS.as_str(),
        ],
        rows,
    );
    if let Some(gap) = &readout.gap {
        let gap = copy::stack_remote_candidates_gap(format!("{gap:?}"));
        text.push_str(&format!("{gap}\n"));
    }
    text
}

pub fn list_rejections(rejected: &[shared_types::StackDiscoveryRejection]) -> String {
    let rows = rejected
        .iter()
        .map(|candidate| {
            [sanitize(&candidate.branch_names.join(", ")), sanitize(&candidate.reason)]
        })
        .collect();
    render_table(
        &copy::STACK_REJECTIONS_TITLE,
        [copy::STACK_HEADER_BRANCHES.as_str(), copy::STACK_HEADER_REASON.as_str()],
        rows,
    )
}

pub fn show(stack: &Stack) -> String {
    let identity = match stack.display_name.as_deref() {
        Some(name) => format!("{} — {}", sanitize(name), sanitize(stack.id.as_str())),
        None => sanitize(stack.id.as_str()),
    };
    let title = copy::stack_show_title(identity, sanitize(&stack.trunk_branch));
    let rows = stack_order(&stack.nodes, &stack.edges)
        .into_iter()
        .map(|index| {
            let node = &stack.nodes[index];
            [sanitize(&node.branch_name), sanitize(&node.tip_oid)]
        })
        .collect();
    render_table(
        &title,
        [copy::STACK_HEADER_BRANCH.as_str(), copy::STACK_HEADER_TIP.as_str()],
        rows,
    )
}

pub fn stale_lines(stale_tips: &[StaleTip]) -> String {
    stale_tips
        .iter()
        .map(|stale| {
            let branch = sanitize(&stale.branch_name);
            let oid = sanitize(&stale.stored_tip_oid);
            let line = match stale.live_ref {
                LiveRefState::Moved => copy::stack_stale_moved(branch, oid),
                LiveRefState::Missing => copy::stack_stale_missing(branch, oid),
            };
            format!("{line}\n")
        })
        .collect()
}

pub fn create(stack: &Stack) -> String {
    format!("{}\n", copy::stack_created(sanitize(stack.id.as_str())))
}

pub fn plan(draft: Option<&StackPlanDraft>) -> String {
    let Some(draft) = draft else {
        return format!("{}\n", copy::STACK_PLAN_ABSENT);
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
    render_table(
        &plan_title(draft),
        [
            copy::STACK_HEADER_ID.as_str(),
            copy::STACK_HEADER_BRANCH.as_str(),
            copy::STACK_HEADER_TITLE.as_str(),
            copy::STACK_HEADER_SOURCE.as_str(),
        ],
        rows,
    )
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
    let mut text = render_table(
        &plan_title(draft),
        [
            copy::STACK_HEADER_ID.as_str(),
            copy::STACK_HEADER_BRANCH.as_str(),
            copy::STACK_HEADER_TITLE.as_str(),
            copy::STACK_HEADER_SOURCE.as_str(),
            copy::STACK_HEADER_BASE.as_str(),
        ],
        rows,
    );
    let layer_lines = layer_faults(&draft.layers, branches, owned)
        .into_iter()
        .enumerate()
        .filter_map(|(number, fault)| fault.map(|f| copy::stack_plan_layer(number + 1, f)));
    let lines: Vec<String> = stack_name_fault(&draft.display_name)
        .map(|fault| texts::errors::shown(fault.message()).to_owned())
        .into_iter()
        .chain(layer_lines)
        .collect();
    if lines.is_empty() {
        text.push_str(&format!("{}\n", copy::STACK_PLAN_VALID));
    }
    text.extend(lines.iter().map(|line| format!("{}\n", copy::stack_plan_validation(line))));
    text
}

fn plan_title(draft: &StackPlanDraft) -> String {
    copy::stack_plan_title(sanitize(&draft.display_name))
}

pub fn plan_discarded(discarded: bool) -> String {
    let text = if discarded { copy::STACK_PLAN_DISCARDED } else { copy::STACK_PLAN_NOT_DISCARDED };
    format!("{text}\n")
}

fn plan_source(source: &StackPlanLayerSource) -> String {
    match source {
        StackPlanLayerSource::Existing { branch } => {
            copy::stack_plan_source_existing(sanitize(branch))
        }
        StackPlanLayerSource::Commits { oids } => copy::stack_plan_source_commits(oids.len()),
        StackPlanLayerSource::Empty => copy::STACK_PLAN_SOURCE_EMPTY.to_owned(),
    }
}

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
        "{}\n{}\n",
        render_table(
            &copy::STACK_BINDINGS_TITLE,
            [
                copy::STACK_HEADER_BRANCH.as_str(),
                copy::STACK_HEADER_PR.as_str(),
                copy::STACK_HEADER_STATE.as_str()
            ],
            rows
        ),
        copy::confirmation_token(sanitize(token))
    )
}

pub fn bind_provider(stack: &Stack) -> String {
    format!("{}\n", copy::stack_bound(stack.nodes.len(), sanitize(stack.id.as_str())))
}

pub fn delete(stack_id: &str) -> String {
    format!("{}\n", copy::stack_deleted(sanitize(stack_id)))
}

fn topology(title: &str, edges: &[StackPreviewEdge]) -> String {
    let rows = edges
        .iter()
        .map(|edge| {
            [sanitize(&edge.child_branch), sanitize(&edge.parent_branch), edge.primary.to_string()]
        })
        .collect();
    render_table(
        title,
        [
            copy::STACK_HEADER_CHILD.as_str(),
            copy::STACK_HEADER_PARENT.as_str(),
            copy::STACK_HEADER_PRIMARY.as_str(),
        ],
        rows,
    )
}

fn current_topology(edges: &[StackPreviewEdge]) -> String {
    let rows = edges
        .iter()
        .map(|edge| {
            let tip = match &edge.child_oid {
                Some(oid) => sanitize(oid),
                None => copy::STACK_TIP_UNAVAILABLE.to_owned(),
            };
            [
                sanitize(&edge.child_branch),
                sanitize(&edge.parent_branch),
                edge.primary.to_string(),
                tip,
            ]
        })
        .collect();
    render_table(
        &copy::STACK_BEFORE_TITLE,
        [
            copy::STACK_HEADER_CHILD.as_str(),
            copy::STACK_HEADER_PARENT.as_str(),
            copy::STACK_HEADER_PRIMARY.as_str(),
            copy::STACK_HEADER_CURRENT_TIP.as_str(),
        ],
        rows,
    )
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
    text.push_str(&topology(&copy::STACK_PREVIEW_TITLE, &preview.after_edges));
    for branch_name in &preview.leaving_branches {
        text.push_str(&leaving(branch_name));
        text.push('\n');
    }
    if let Some(sentence) = texts::consequence::signature_loss(preview.signatures) {
        text.push_str(&sentence);
        text.push('\n');
    }
    if show_verdicts {
        let rows = preview
            .nodes
            .iter()
            .map(|node| [sanitize(&node.branch_name), verdict_label(node.verdict).to_owned()])
            .collect();
        text.push_str(&render_table(
            &copy::STACK_VERDICTS_TITLE,
            [copy::STACK_HEADER_BRANCH.as_str(), copy::STACK_HEADER_VERDICT.as_str()],
            rows,
        ));
    }
    for node in preview.nodes.iter().filter(|node| !node.conflicted_paths.is_empty()) {
        text.push_str(&conflicts(node));
    }
    text
}

fn conflicts(node: &StackNodePreview) -> String {
    let mut text = format!("{}\n", copy::stack_conflicts_in(sanitize(&node.branch_name)));
    for path in &node.conflicted_paths {
        text.push_str(&format!("  {}\n", sanitize(path)));
    }
    if node.more_conflicted_paths > 0 {
        let more = copy::stack_conflicts_more(node.more_conflicted_paths);
        text.push_str(&format!("  {more}\n"));
    }
    text
}

pub fn leaving(branch_name: &str) -> String {
    copy::stack_leaves(sanitize(branch_name))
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
    operation_line(operation, &state_label(&operation.state))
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
    operation_line(operation, label)
}

fn operation_line(operation: &StackOperation, state: &str) -> String {
    let id = sanitize(operation.id.as_str());
    let stack = sanitize(operation.stack_id.as_str());
    format!("{}\n", copy::stack_operation_line(id, stack, state))
}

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
    render_table(
        &copy::STACK_RESTORE_POINTS_TITLE,
        [copy::STACK_HEADER_OPERATION.as_str(), copy::STACK_HEADER_STATUS.as_str()],
        rows,
    )
}

pub fn restore(restore: &StackBackupRestore) -> String {
    let operation = sanitize(restore.operation_id.as_str());
    format!("{}\n", copy::stack_restored_refs(restore.restored_refs.len(), operation))
}

pub fn submission_preview(preview: &StackSubmissionPreview, token: &str) -> String {
    let rows = preview
        .planned_actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let (branch, description) = match action {
                StackSubmissionAction::LeasePush { layer, .. } => {
                    (layer.branch_name.clone(), copy::STACK_SUBMISSION_PUSH.to_owned())
                }
                StackSubmissionAction::CreateChangeRequest {
                    branch_name, target_branch, ..
                } => (branch_name.clone(), copy::stack_submission_create(sanitize(target_branch))),
                StackSubmissionAction::RetargetBase { branch_name, projected_base, .. } => (
                    branch_name.clone(),
                    copy::stack_submission_retarget(sanitize(&projected_base.target_branch)),
                ),
                StackSubmissionAction::UnstackPullRequest { branch_name, .. } => {
                    (branch_name.clone(), copy::STACK_SUBMISSION_UNSTACK.to_owned())
                }
                StackSubmissionAction::AddToNativeStack { branch_name, .. } => {
                    (branch_name.clone(), copy::STACK_SUBMISSION_ADD.to_owned())
                }
                StackSubmissionAction::CreateNativeStack { projected_chain, .. } => (
                    projected_chain.bottom_to_top_branches.join(", "),
                    copy::STACK_SUBMISSION_NATIVE.to_owned(),
                ),
            };
            [(index + 1).to_string(), sanitize(&branch), description]
        })
        .collect();
    format!(
        "{}\n{}\n",
        render_table(
            &copy::STACK_SUBMISSION_TITLE,
            [
                copy::STACK_HEADER_ORDER.as_str(),
                copy::STACK_HEADER_BRANCH.as_str(),
                copy::STACK_HEADER_ACTION.as_str()
            ],
            rows
        ),
        copy::confirmation_token(sanitize(token))
    )
}

pub fn submission_receipt(receipt: &StackSubmissionReceipt) -> String {
    format!("{}\n", copy::stack_submitted(sanitize(receipt.operation_id.as_str())))
}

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
    let mut text = render_table(
        &copy::STACK_LAND_TITLE,
        [
            copy::STACK_HEADER_ORDER.as_str(),
            copy::STACK_HEADER_PR.as_str(),
            copy::STACK_HEADER_HEAD.as_str(),
            copy::STACK_HEADER_CURRENT_BASE.as_str(),
        ],
        rows,
    );
    if preview.merge_queue {
        text.push_str(&format!("\n{}", copy::STACK_LAND_QUEUE_NOTE));
    }
    if let Some(number) = approval.queued {
        text.push_str(&format!("\n{}", copy::stack_land_under_way(number)));
    }
    for write in &approval.writes {
        let number = write.change_request_number;
        let action = match write.action {
            StackLandAction::Unstack => copy::stack_land_unstack(number),
            StackLandAction::Retarget => copy::stack_land_retarget(number),
            StackLandAction::Enqueue => copy::stack_land_enqueue(number),
            StackLandAction::Close => copy::stack_land_close(number),
        };
        text.push_str(&format!("\n{action}"));
        if write.later {
            text.push_str(&format!(" {}", copy::STACK_LAND_LATER));
        }
    }
    if let Some(stop) = stop {
        text.push_str(&format!("\n{}", copy::stack_land_stops(sanitize(stop))));
    }
    format!("{text}\n{}\n", copy::confirmation_token(sanitize(token)))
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
    let mut text = render_table(
        &copy::STACK_LAND_RESULT_TITLE,
        [
            copy::STACK_HEADER_BRANCH.as_str(),
            copy::STACK_HEADER_PR.as_str(),
            copy::STACK_HEADER_STATE.as_str(),
        ],
        rows,
    );
    if let Some(failure) = &receipt.failure {
        text.push_str(&format!("{}\n", copy::stack_land_recover_with(sanitize(failure))));
    } else if receipt.recoverable {
        text.push_str(&format!("{}\n", copy::STACK_LAND_UNMERGED));
    }
    if let Some(token) = recovery_token {
        text.push_str(&format!("{}\n", copy::stack_land_recovery_token(sanitize(token))));
    }
    text
}
