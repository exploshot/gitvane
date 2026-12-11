use gpui::Div;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

use crate::atoms::ActionHandler;
use crate::element_ids::{outbox_action_id, outbox_conflict_selector};
use crate::model::OutboxConflictView;
use crate::molecules::action_row;

pub fn outbox_conflict_row(
    view: &OutboxConflictView,
    on_action: &ActionHandler<PullRequestSnapshotOperation>,
) -> Div {
    action_row(
        outbox_conflict_selector(&view.idempotency_key),
        &view.summary,
        view.reason,
        &view.actions,
        |label| outbox_action_id(&view.idempotency_key, label),
        on_action,
        true,
    )
}
