use gpui::Div;

use crate::atoms::ActionHandler;
use crate::element_ids::{outbox_action_id, outbox_conflict_selector};
use crate::model::{OutboxConflictView, OutboxIntent};
use crate::molecules::action_row;

pub fn outbox_conflict_row(
    view: &OutboxConflictView,
    on_action: &ActionHandler<OutboxIntent>,
) -> Div {
    action_row(
        outbox_conflict_selector(&view.idempotency_key),
        &view.summary,
        view.reason,
        &view.actions,
        |label| outbox_action_id(&view.idempotency_key, label),
        on_action,
        |_| None,
    )
}
