use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, div};
use gpui_base::{h_flex, v_flex};
use gpui_component::input::InputState;
use shared_types::agent_bus::{
    BusConversationEntry, BusConversationReceipt, BusDeliverySummary, BusMailbox, BusPrincipalId,
    BusProvenance, PHONE_PRINCIPAL_PREFIX,
};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, ScrollRegion, action_click, action_press,
    action_press_if, badge, button, input_field, meta_text, secondary_button,
};
use crate::copy;
use crate::element_ids::{
    AGENT_BUS_HELD_MORE_ID, AGENT_BUS_OLDER_ID, AGENT_BUS_PANEL_SELECTOR, AGENT_BUS_STEER_SEND_ID,
    AGENT_BUS_UNAVAILABLE_SELECTOR, agent_bus_mode_id, agent_bus_release_id,
};
use crate::messages::escape_control;
use crate::model::{AgentChannelsModel, BusList, ChannelAction, ConversationThread, MAILBOX_MODES};
use crate::molecules::{
    Segment, centred_empty_state, option_row, segmented_control, titled_section,
};
use crate::theme::ThemeStyle;

type Handler = ActionHandler<ChannelAction>;

fn receipt_line(receipt: &BusConversationReceipt) -> String {
    let state = copy::bus_delivery_state(receipt.state);
    let line = format!(
        "{}{}{state}",
        escape_control(&receipt.recipient.0),
        copy::AGENT_CHANNELS_SEPARATOR
    );
    match &receipt.refusal_reason {
        Some(reason) => {
            format!("{line}{}{}", copy::AGENT_CHANNELS_LABEL_SEPARATOR, escape_control(reason))
        }
        None => line,
    }
}

fn thread_rows(thread: &ConversationThread<'_>) -> Div {
    v_flex()
        .gap_2()
        .child(meta_text(thread.title.clone()))
        .children(thread.entries.iter().map(|entry| message_row(entry)))
}

fn message_row(entry: &BusConversationEntry) -> Div {
    let message = &entry.message;
    let from_human = message.provenance == BusProvenance::Human;
    let tone = if from_human { BadgeTone::Accent } else { BadgeTone::Neutral };
    let sender = match message.sender.0.strip_prefix(PHONE_PRINCIPAL_PREFIX) {
        Some(fingerprint) if from_human => copy::agent_bus_from_phone(fingerprint),
        _ if from_human => copy::AGENT_BUS_FROM_YOU.to_owned(),
        _ => escape_control(&message.sender.0),
    };
    let state = entry.delivery.as_ref().map(|receipt| copy::bus_delivery_state(receipt.state));
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .child(badge(copy::bus_kind(message.kind), tone))
                .child(meta_text(sender))
                .children(state.map(meta_text)),
        )
        .child(div().type_primary().child(escape_control(&message.body)))
        .children(entry.receipts.iter().map(|receipt| meta_text(receipt_line(receipt))))
}

fn mailbox_row(mailbox: &BusMailbox, on_action: &Handler) -> Div {
    let principal = &mailbox.principal_id;
    let segments = MAILBOX_MODES
        .into_iter()
        .map(|mode| Segment {
            id: agent_bus_mode_id(&principal.0, &format!("{mode:?}")),
            label: copy::bus_mailbox_mode(mode).into(),
            active: mailbox.mode == mode,
            focus: None,
            on_click: action_press(on_action, ChannelAction::SetMode(principal.clone(), mode)),
        })
        .collect();
    option_row(escape_control(&principal.0), segmented_control(segments))
}

fn held_row(principal: &BusPrincipalId, row: &BusDeliverySummary, on_action: &Handler) -> Div {
    let sender = escape_control(&row.sender.0);
    let release = ChannelAction::Release(principal.clone(), row.id.clone());
    option_row(
        format!("{}{}{sender}", copy::bus_kind(row.kind), copy::AGENT_CHANNELS_SEPARATOR),
        secondary_button(
            agent_bus_release_id(&row.id.0),
            copy::AGENT_BUS_RELEASE,
            action_click(on_action, release),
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
    let steer_row = h_flex().gap_2().child(div().flex_1().child(input_field(steer))).child(button(
        ButtonKind::Primary,
        AGENT_BUS_STEER_SEND_ID,
        copy::AGENT_BUS_STEER_SEND,
        action_press_if(model.draft_ready(), on_action, ChannelAction::SendSteer),
    ));
    let snapshot = model.bus_snapshot();
    let question = model.question().map(|entry| {
        titled_section(
            copy::AGENT_BUS_QUESTION_HEADING,
            [],
            [message_row(entry)],
            copy::AGENT_BUS_EMPTY,
        )
    });
    let held =
        snapshot.into_iter().flat_map(|snapshot| &snapshot.held).flat_map(|(principal, rows)| {
            rows.iter().map(move |row| held_row(principal, row, on_action))
        });
    let older = snapshot.is_some_and(|snapshot| snapshot.more_conversation).then(|| {
        secondary_button(
            AGENT_BUS_OLDER_ID,
            copy::AGENT_BUS_LOAD_OLDER,
            action_click(on_action, ChannelAction::LoadMore(BusList::Conversation)),
        )
        .into_any_element()
    });
    v_flex()
        .debug_selector(|| AGENT_BUS_PANEL_SELECTOR.to_owned())
        .size_full()
        .scroll_y(AGENT_BUS_PANEL_SELECTOR)
        .p_3()
        .gap_3()
        .children(model.thread_selected().then(|| {
            secondary_button(
                crate::element_ids::AGENT_BUS_ALL_THREADS_ID,
                copy::AGENT_BUS_ALL_THREADS,
                action_click(on_action, ChannelAction::AllThreads),
            )
        }))
        .children(question)
        .child(steer_row)
        .child(titled_section(
            copy::AGENT_BUS_CONVERSATION,
            older,
            model.threads().iter().map(thread_rows),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_BUS_MAILBOXES,
            [],
            snapshot
                .into_iter()
                .flat_map(|snapshot| &snapshot.mailboxes)
                .map(|mailbox| mailbox_row(mailbox, on_action)),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(titled_section(copy::AGENT_BUS_HELD, [], held, copy::AGENT_BUS_HELD_EMPTY))
        .children(snapshot.is_some_and(|snapshot| snapshot.more_held).then(|| {
            secondary_button(
                AGENT_BUS_HELD_MORE_ID,
                copy::AGENT_RUNS_LOAD_MORE,
                action_click(on_action, ChannelAction::LoadMore(BusList::Held)),
            )
        }))
        .into_any_element()
}
