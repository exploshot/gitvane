use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, div};
use gpui_base::v_flex;
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button, input_field,
    meta_text,
};
use crate::copy;
use crate::element_ids::{
    AGENT_BUS_PANEL_SELECTOR, AGENT_BUS_STEER_SEND_ID, AGENT_BUS_UNAVAILABLE_SELECTOR,
    agent_bus_mode_id, agent_bus_release_id,
};
use crate::model::{AgentChannelsModel, BusRow, ChannelAction, HeldRow, MAILBOX_MODES, MailboxRow};
use crate::molecules::{
    Segment, centred_empty_state, option_row, segmented_control, titled_section,
};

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
                .children(row.state.map(meta_text)),
        )
        .child(div().text_sm().child(row.body))
}

fn mailbox_row(row: MailboxRow, on_action: &Handler) -> Div {
    let segments = MAILBOX_MODES
        .into_iter()
        .map(|mode| Segment {
            id: agent_bus_mode_id(&row.principal.0, &format!("{mode:?}")),
            label: copy::bus_mailbox_mode(mode).into(),
            active: row.mode == mode,
            enabled: true,
            focus: None,
            on_click: Box::new(action_click(
                on_action,
                ChannelAction::SetMode(row.principal.clone(), mode),
            )),
        })
        .collect();
    option_row(row.label, segmented_control(segments))
}

fn held_row(row: HeldRow, on_action: &Handler) -> Div {
    option_row(
        row.label,
        button(
            ButtonKind::Secondary,
            agent_bus_release_id(&row.delivery.0),
            copy::AGENT_BUS_RELEASE,
            true,
            action_click(on_action, ChannelAction::Release(row.principal, row.delivery)),
        ),
    )
}

pub fn agent_bus_panel(
    model: &AgentChannelsModel,
    steer: &Entity<InputState>,
    on_action: &Handler,
) -> AnyElement {
    if model.bus.ready().is_some_and(Option::is_none) {
        return centred_empty_state(
            IconName::Info,
            copy::AGENT_BUS_UNAVAILABLE_TITLE,
            copy::AGENT_BUS_UNAVAILABLE,
            AGENT_BUS_UNAVAILABLE_SELECTOR,
        )
        .into_any_element();
    }
    let steer_row =
        div().flex().items_center().gap_2().child(div().flex_1().child(input_field(steer))).child(
            button(
                ButtonKind::Primary,
                AGENT_BUS_STEER_SEND_ID,
                copy::AGENT_BUS_STEER_SEND,
                model.draft_ready(),
                action_click(on_action, ChannelAction::SendSteer),
            ),
        );
    let question = model.question_row().map(|row| {
        titled_section(
            copy::AGENT_BUS_QUESTION_HEADING,
            [],
            [message_row(row)],
            copy::AGENT_BUS_EMPTY,
        )
    });
    v_flex()
        .id(AGENT_BUS_PANEL_SELECTOR)
        .debug_selector(|| AGENT_BUS_PANEL_SELECTOR.to_owned())
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .children(question)
        .child(steer_row)
        .child(titled_section(
            copy::AGENT_BUS_CONVERSATION,
            [],
            model.bus_rows().into_iter().map(message_row),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_BUS_MAILBOXES,
            [],
            model.mailbox_rows().into_iter().map(|row| mailbox_row(row, on_action)),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_BUS_HELD,
            [],
            model.held_rows().into_iter().map(|row| held_row(row, on_action)),
            copy::AGENT_BUS_HELD_EMPTY,
        ))
        .into_any_element()
}
