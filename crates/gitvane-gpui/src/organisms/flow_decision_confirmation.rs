use gpui::AnyElement;

use crate::atoms::{ActionHandler, action_click};
use crate::copy;
use crate::element_ids::FLOW_DECISION_CONFIRMATION;
use crate::messages::escape_control;
use crate::model::{FlowAction, FlowLibraryModel};
use crate::organisms::{discard_confirmation, scrim_modal};

pub fn flow_decision_confirmation(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let (execution, decision) = model.runs().pending_decision()?;
    let title = escape_control(&execution.package.title);
    let subject: Vec<String> =
        [Some(title), model.runs().started_from(&execution.id)].into_iter().flatten().collect();
    Some(scrim_modal(discard_confirmation(
        FLOW_DECISION_CONFIRMATION,
        decision.label(),
        &subject.join(copy::FLOW_RUN_SEPARATOR),
        copy::AGENT_RUNS_FLOW_DECISION_WARNING,
        decision.label(),
        Box::new(action_click(on_action, FlowAction::ConfirmDecision)),
        Box::new(action_click(on_action, FlowAction::DismissDecision)),
    )))
}
