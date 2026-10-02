use crate::views::{render_table, sanitize};
use shared_types::{
    Stack, StackBackupRestore, StackNodePreviewVerdict, StackOperation, StackOperationState,
    StackPreview, StackPreviewEdge, StackRestorePoint, StackRestorePointStatus,
};

const LIST_TITLE: &str = "Stacks";
const LIST_HEADERS: [&str; 3] = ["ID", "TRUNK", "NODES"];

pub fn list(stacks: &[Stack]) -> String {
    let rows = stacks
        .iter()
        .map(|stack| {
            [
                sanitize(stack.id.as_str()),
                sanitize(&stack.trunk_branch),
                stack.nodes.len().to_string(),
            ]
        })
        .collect();
    render_table(LIST_TITLE, LIST_HEADERS, rows)
}

const SHOW_TITLE_PREFIX: &str = "Stack ";
const SHOW_HEADERS: [&str; 2] = ["BRANCH", "TIP"];

pub fn show(stack: &Stack) -> String {
    let title = format!(
        "{SHOW_TITLE_PREFIX}{} (trunk {})",
        sanitize(stack.id.as_str()),
        sanitize(&stack.trunk_branch)
    );
    let rows = stack
        .nodes
        .iter()
        .map(|node| [sanitize(&node.branch_name), sanitize(&node.tip_oid)])
        .collect();
    render_table(&title, SHOW_HEADERS, rows)
}

pub fn create(stack: &Stack) -> String {
    format!("created stack {}\n", sanitize(stack.id.as_str()))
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
    if show_verdicts {
        let rows = preview
            .nodes
            .iter()
            .map(|node| [sanitize(&node.branch_name), verdict_label(node.verdict).to_owned()])
            .collect();
        text.push_str(&render_table(VERDICTS_TITLE, VERDICT_HEADERS, rows));
    }
    text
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
