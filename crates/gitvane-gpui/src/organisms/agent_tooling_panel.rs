use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use gpui_base::v_flex;

use super::consequence_confirmation;
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button, meta_text,
    muted_text, toggle,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TOOLING_APPROVE_ID, AGENT_TOOLING_CONFIRMATION, AGENT_TOOLING_PANEL_SELECTOR,
    AGENT_TOOLING_PREVIEW_ID, AGENT_TOOLING_UNAVAILABLE_SELECTOR, agent_tooling_scope_id,
    agent_tooling_server_id, agent_tooling_tool_id,
};
use crate::model::{
    APPROVAL_SCOPES, AgentChannelsModel, CallRow, ChannelAction, ServerRow, ToolChoice,
};
use crate::molecules::{
    Segment, centred_empty_state, inspector_field_row, option_row, segmented_control,
    selectable_tab, titled_section,
};

type Handler = ActionHandler<ChannelAction>;

fn scope_row(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    let segments = APPROVAL_SCOPES
        .into_iter()
        .map(|scope| Segment {
            id: agent_tooling_scope_id(&format!("{scope:?}")),
            label: copy::tooling_scope(scope).into(),
            active: model.scope() == Some(scope),
            enabled: true,
            focus: None,
            on_click: Box::new(action_click(on_action, ChannelAction::SetScope(scope))),
        })
        .collect();
    option_row(copy::AGENT_TOOLING_SCOPE, segmented_control(segments))
}

fn tool_row(choice: ToolChoice, on_action: &Handler) -> Div {
    let control = if choice.allowed {
        selectable_tab(
            agent_tooling_tool_id(&format!("{:?}", choice.tool)),
            choice.decision,
            choice.selected,
            action_click(on_action, ChannelAction::ToggleTool(choice.tool)),
        )
        .into_any_element()
    } else {
        badge(choice.decision, BadgeTone::Neutral).into_any_element()
    };
    option_row(choice.label, control)
}

fn server_row(row: ServerRow, on_action: &Handler) -> Div {
    let action = ChannelAction::SetActivation {
        server_id: row.server_id.clone(),
        digest: row.digest.clone(),
        active: !row.active,
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(row.label))
        .child(badge(row.state, row.tone))
        .child(toggle(
            agent_tooling_server_id(&row.server_id),
            row.active,
            row.toggleable,
            action_click(on_action, action),
        ))
}

fn call_row(row: CallRow) -> Div {
    v_flex().child(div().text_sm().truncate().child(row.headline)).child(meta_text(row.detail))
}

fn grant_section(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    let body: Vec<Div> = model
        .grant_facts()
        .into_iter()
        .map(|fact| inspector_field_row(fact.label, fact.value, None))
        .chain(model.tool_choices().into_iter().map(|choice| tool_row(choice, on_action)))
        .collect();
    let empty =
        if model.live() { copy::AGENT_TOOLING_NO_PREVIEW } else { copy::AGENT_TOOLING_NOT_LIVE };
    titled_section(copy::AGENT_TOOLING_GRANT, [], body, empty)
        .child(muted_text(copy::AGENT_TOOLING_NEXT_LAUNCH))
        .child(
            div()
                .flex()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    AGENT_TOOLING_PREVIEW_ID,
                    copy::AGENT_TOOLING_PREVIEW,
                    model.live(),
                    action_click(on_action, ChannelAction::PreviewGrant),
                ))
                .child(button(
                    ButtonKind::Primary,
                    AGENT_TOOLING_APPROVE_ID,
                    copy::AGENT_TOOLING_APPROVE,
                    model.live() && !model.selected_tools().is_empty(),
                    action_click(on_action, ChannelAction::ApproveGrant),
                )),
        )
}

pub fn agent_tooling_panel(model: &AgentChannelsModel, on_action: &Handler) -> AnyElement {
    if model.tooling.failed() {
        return centred_empty_state(
            IconName::Info,
            copy::AGENT_TOOLING_UNAVAILABLE_TITLE,
            copy::AGENT_TOOLING_UNAVAILABLE,
            AGENT_TOOLING_UNAVAILABLE_SELECTOR,
        )
        .into_any_element();
    }
    let panel = v_flex()
        .id(AGENT_TOOLING_PANEL_SELECTOR)
        .debug_selector(|| AGENT_TOOLING_PANEL_SELECTOR.to_owned())
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3();
    if model.tooling.ready().is_none() {
        return panel.child(muted_text(copy::JOB_LOADING_AGENT_TOOLING)).into_any_element();
    }
    let confirmation = model.confirmation().map(|(text, consequence)| {
        consequence_confirmation(
            AGENT_TOOLING_CONFIRMATION,
            &text,
            &consequence,
            Box::new(action_click(on_action, ChannelAction::ConfirmPending)),
            Box::new(action_click(on_action, ChannelAction::DismissPending)),
        )
    });
    panel
        .children(confirmation)
        .child(scope_row(model, on_action))
        .child(grant_section(model, on_action))
        .child(titled_section(
            copy::AGENT_TOOLING_SERVERS,
            [],
            model.server_rows().into_iter().map(|row| server_row(row, on_action)),
            copy::AGENT_TOOLING_SERVERS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_TOOLING_CALLS,
            [],
            model.call_rows().into_iter().map(call_row),
            copy::AGENT_TOOLING_CALLS_EMPTY,
        ))
        .into_any_element()
}
