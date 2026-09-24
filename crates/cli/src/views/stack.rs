use crate::views::{render_table, sanitize};
use shared_types::{
    Stack, StackBackupRestore, StackOperation, StackOperationState, StackPreview,
    StackRestorePoint, StackRestorePointStatus,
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
const PREVIEW_HEADERS: [&str; 3] = ["CHILD", "PARENT", "PRIMARY"];

pub fn preview(preview: &StackPreview) -> String {
    let rows = preview
        .after_edges
        .iter()
        .map(|edge| {
            [sanitize(&edge.child_branch), sanitize(&edge.parent_branch), edge.primary.to_string()]
        })
        .collect();
    render_table(PREVIEW_TITLE, PREVIEW_HEADERS, rows)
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
