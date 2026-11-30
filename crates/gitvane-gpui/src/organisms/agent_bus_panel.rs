use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, div};
use gpui_base::v_flex;
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button, input_field,
    meta_text, muted_text, section_title,
};
use crate::copy;
use crate::element_ids::{
    AGENT_BUS_CONVERSATION_ID, AGENT_BUS_CONVERSATION_SELECTOR, AGENT_BUS_PANEL_SELECTOR,
    AGENT_BUS_REFRESH_ID, AGENT_BUS_STEER_SEND_ID, AGENT_BUS_UNAVAILABLE_SELECTOR,
    agent_bus_mode_id, agent_bus_release_id,
};
use crate::model::{
    AgentChannelsModel, BusRow, ChannelAction, HeldRow, MAILBOX_MODES, MailboxRow, mode_label,
};
use crate::molecules::{centred_empty_state, selectable_tab};

type Handler = ActionHandler<ChannelAction>;

fn message_row(row: BusRow) -> Div {
    let tone = if row.from_you { BadgeTone::Accent } else { BadgeTone::Neutral };
    let sender = if row.from_you { copy::AGENT_BUS_FROM_YOU.to_owned() } else { row.sender };
    v_flex()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(row.kind, tone))
                .child(meta_text(sender))
                .child(meta_text(row.state)),
        )
        .child(div().text_sm().child(row.body))
}

fn mailbox_row(row: MailboxRow, on_action: &Handler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(row.label.clone()))
        .children(MAILBOX_MODES.into_iter().map(|mode| {
            selectable_tab(
                agent_bus_mode_id(&row.label, mode_label(mode)),
                mode_label(mode),
                row.mode == mode,
                action_click(on_action, ChannelAction::SetMode(row.principal.clone(), mode)),
            )
        }))
}

fn held_row(row: HeldRow, on_action: &Handler) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(row.label))
        .child(button(
            ButtonKind::Secondary,
            agent_bus_release_id(&row.delivery.0),
            copy::AGENT_BUS_RELEASE,
            true,
            action_click(on_action, ChannelAction::Release(row.principal, row.delivery)),
        ))
}

fn section(title: &'static str, body: impl IntoIterator<Item = Div>, empty: &'static str) -> Div {
    let rows: Vec<Div> = body.into_iter().collect();
    let empty_line = rows.is_empty().then(|| muted_text(empty));
    v_flex().gap_2().child(section_title(title)).children(rows).children(empty_line)
}

pub fn agent_bus_panel(
    model: &AgentChannelsModel,
    steer: &Entity<InputState>,
    on_action: &Handler,
) -> AnyElement {
    if model.bus_unavailable() {
        return centred_empty_state(
            IconName::Info,
            copy::AGENT_BUS_UNAVAILABLE_TITLE,
            copy::AGENT_BUS_UNAVAILABLE,
            AGENT_BUS_UNAVAILABLE_SELECTOR,
        )
        .into_any_element();
    }
    let steer_row = div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().child(input_field(steer)))
        .child(button(
            ButtonKind::Primary,
            AGENT_BUS_STEER_SEND_ID,
            copy::AGENT_BUS_STEER_SEND,
            model.draft_ready(),
            action_click(on_action, ChannelAction::SendSteer),
        ))
        .child(button(
            ButtonKind::Ghost,
            AGENT_BUS_REFRESH_ID,
            copy::AGENT_BUS_REFRESH,
            true,
            action_click(on_action, ChannelAction::Refresh),
        ));
    v_flex()
        .id(AGENT_BUS_CONVERSATION_ID)
        .debug_selector(|| AGENT_BUS_PANEL_SELECTOR.to_owned())
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .child(steer_row)
        .child(
            section(
                copy::AGENT_BUS_CONVERSATION,
                model.bus_rows().into_iter().map(message_row),
                copy::AGENT_BUS_EMPTY,
            )
            .debug_selector(|| AGENT_BUS_CONVERSATION_SELECTOR.to_owned()),
        )
        .child(section(
            copy::AGENT_BUS_MAILBOXES,
            model.mailbox_rows().into_iter().map(|row| mailbox_row(row, on_action)),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(section(
            copy::AGENT_BUS_HELD,
            model.held_rows().into_iter().map(|row| held_row(row, on_action)),
            copy::AGENT_BUS_HELD_EMPTY,
        ))
        .into_any_element()
}
