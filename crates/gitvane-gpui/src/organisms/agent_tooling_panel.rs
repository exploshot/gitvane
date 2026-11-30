use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, meta_text, muted_text,
    section_title, toggle,
};
use crate::copy;
use crate::element_ids::{
    AGENT_TOOLING_APPROVE_ID, AGENT_TOOLING_PANEL_SELECTOR, AGENT_TOOLING_PREVIEW_ID,
    AGENT_TOOLING_REFRESH_ID, agent_tooling_scope_id, agent_tooling_server_id,
    agent_tooling_tool_id,
};
use crate::model::{
    APPROVAL_SCOPES, AgentChannelsModel, CallRow, ChannelAction, ServerRow, ToolChoice, scope_label,
};
use crate::molecules::{inspector_field_row, selectable_tab};

type Handler = ActionHandler<ChannelAction>;

fn scope_row(model: &AgentChannelsModel, on_action: &Handler) -> Div {
    div().flex().gap_1().children(APPROVAL_SCOPES.into_iter().map(|scope| {
        selectable_tab(
            agent_tooling_scope_id(scope_label(scope)),
            scope_label(scope),
            model.scope() == Some(scope),
            action_click(on_action, ChannelAction::SetScope(scope)),
        )
    }))
}

fn tool_row(choice: ToolChoice, on_action: &Handler) -> Div {
    let label = div().flex_1().min_w_0().child(choice.label);
    let control = if choice.allowed {
        selectable_tab(
            agent_tooling_tool_id(choice.label),
            choice.decision,
            choice.selected,
            action_click(on_action, ChannelAction::ToggleTool(choice.tool)),
        )
        .into_any_element()
    } else {
        badge(choice.decision, BadgeTone::Neutral).into_any_element()
    };
    div().flex().items_center().gap_2().child(label).child(control)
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
        .child(div().flex_1().min_w_0().truncate().child(row.server_id.clone()))
        .child(badge(row.state, row.tone))
        .child(toggle(
            agent_tooling_server_id(&row.server_id),
            row.active,
            row.definition_present,
            action_click(on_action, action),
        ))
}

fn call_row(row: CallRow) -> Div {
    v_flex().child(div().text_sm().truncate().child(row.headline)).child(meta_text(row.detail))
}

fn section(title: &'static str, rows: Vec<Div>, empty: &'static str) -> Div {
    let empty_line = rows.is_empty().then(|| muted_text(empty));
    v_flex().gap_2().child(section_title(title)).children(rows).children(empty_line)
}

pub fn agent_tooling_panel(model: &AgentChannelsModel, on_action: &Handler) -> AnyElement {
    let choices = model.tool_choices();
    let can_approve = !model.selected_tools().is_empty();
    let grant_body: Vec<Div> = if model.previewed() {
        model
            .grant_facts()
            .into_iter()
            .map(|(label, value)| inspector_field_row(label, value, None))
            .chain(choices.into_iter().map(|choice| tool_row(choice, on_action)))
            .collect()
    } else {
        Vec::new()
    };
    v_flex()
        .id(AGENT_TOOLING_PANEL_SELECTOR)
        .debug_selector(|| AGENT_TOOLING_PANEL_SELECTOR.to_owned())
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(copy::AGENT_TOOLING_SCOPE))
                .child(scope_row(model, on_action))
                .child(div().flex_1())
                .child(button(
                    ButtonKind::Ghost,
                    AGENT_TOOLING_REFRESH_ID,
                    copy::AGENT_BUS_REFRESH,
                    true,
                    action_click(on_action, ChannelAction::Refresh),
                )),
        )
        .child(
            section(copy::AGENT_TOOLING_GRANT, grant_body, copy::AGENT_TOOLING_NO_PREVIEW).child(
                div()
                    .flex()
                    .gap_2()
                    .child(button(
                        ButtonKind::Secondary,
                        AGENT_TOOLING_PREVIEW_ID,
                        copy::AGENT_TOOLING_PREVIEW,
                        true,
                        action_click(on_action, ChannelAction::PreviewGrant),
                    ))
                    .child(button(
                        ButtonKind::Primary,
                        AGENT_TOOLING_APPROVE_ID,
                        copy::AGENT_TOOLING_APPROVE,
                        can_approve,
                        action_click(on_action, ChannelAction::ApproveGrant),
                    )),
            ),
        )
        .child(section(
            copy::AGENT_TOOLING_SERVERS,
            model.server_rows().into_iter().map(|row| server_row(row, on_action)).collect(),
            copy::AGENT_TOOLING_SERVERS_EMPTY,
        ))
        .child(section(
            copy::AGENT_TOOLING_CALLS,
            model.call_rows().into_iter().map(call_row).collect(),
            copy::AGENT_TOOLING_CALLS_EMPTY,
        ))
        .into_any_element()
}
