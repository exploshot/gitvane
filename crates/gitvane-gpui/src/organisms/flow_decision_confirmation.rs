use crate::organisms::modal_around;
use crate::symbols;
use gpui::AnyElement;

use crate::atoms::{ActionHandler, action_click};
use crate::copy;
use crate::element_ids::{FLOW_DECISION_CONFIRMATION, FLOW_DISCARD_CONFIRMATION};
use crate::messages::escape_control;
use crate::model::{FlowAction, FlowLibraryModel, FlowWindow};
use crate::organisms::discard_confirmation;

pub fn flow_decision_confirmation(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let (execution, decision) = model.runs().pending_decision()?;
    let title = escape_control(&execution.package.title);
    let subject: Vec<String> =
        [Some(title), model.runs().started_from(&execution.id)].into_iter().flatten().collect();
    Some(
        modal_around(discard_confirmation(
            FLOW_DECISION_CONFIRMATION,
            decision.label(),
            &subject.join(symbols::DOT_SEPARATOR),
            copy::AGENT_RUNS_FLOW_DECISION_WARNING.as_str(),
            decision.label(),
            Box::new(action_click(on_action, FlowAction::ConfirmDecision)),
            Box::new(action_click(on_action, FlowAction::DismissDecision)),
        ))
        .show(),
    )
}

pub fn flow_discard_confirmation(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let summary = model.selected().filter(|_| model.window() == Some(FlowWindow::Discard))?;
    let warning = if model.discards_stored_draft() {
        copy::FLOW_DISCARD_STORED_WARNING
    } else {
        copy::FLOW_DISCARD_EDITS_WARNING
    };
    Some(
        modal_around(discard_confirmation(
            FLOW_DISCARD_CONFIRMATION,
            copy::FLOW_DISCARD_TITLE.as_str(),
            &escape_control(&copy::flow_name(&summary.id, &summary.name)),
            warning.as_str(),
            copy::COMMON_DISCARD.as_str(),
            Box::new(action_click(on_action, FlowAction::ConfirmDiscard)),
            Box::new(action_click(on_action, FlowAction::CloseWindow)),
        ))
        .show(),
    )
}
