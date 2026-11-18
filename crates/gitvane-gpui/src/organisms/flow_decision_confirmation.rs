use gpui::prelude::*;
use gpui::{AnyElement, deferred};

use crate::atoms::{ActionHandler, action_click};
use crate::copy;
use crate::element_ids::FLOW_DECISION_CONFIRMATION;
use crate::model::{FlowAction, FlowLibraryModel};
use crate::organisms::{discard_confirmation, modal_frame};
use crate::theme;

pub fn flow_decision_confirmation(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    let (execution, decision) = model.runs().pending_decision()?;
    let dialog = discard_confirmation(
        FLOW_DECISION_CONFIRMATION,
        decision.label(),
        &execution.package.title,
        copy::AGENT_RUNS_FLOW_DECISION_WARNING,
        decision.label(),
        Box::new(action_click(on_action, FlowAction::ConfirmDecision)),
        Box::new(action_click(on_action, FlowAction::DismissDecision)),
    );
    Some(
        deferred(modal_frame(dialog).bg(theme::MODAL_SCRIM.rgba()))
            .with_priority(1)
            .into_any_element(),
    )
}
