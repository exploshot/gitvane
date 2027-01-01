use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, div};
use gpui_base::{h_flex, v_flex};
use gpui_component::input::InputState;
use shared_types::agent_bus::{
    BusConversationEntry, BusConversationReceipt, BusDeliverySummary, BusMailbox, BusPrincipalId,
    BusProvenance,
};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, ScrollRegion, action_click, action_press,
    action_press_if, badge, button, meta_text, name_input_field, secondary_button,
};
use crate::copy;
use crate::element_ids::{
    AGENT_BUS_HELD_MORE_ID, AGENT_BUS_OLDER_ID, AGENT_BUS_PANEL_SELECTOR, AGENT_BUS_STEER_SEND_ID,
    AGENT_BUS_UNAVAILABLE_SELECTOR, agent_bus_mailbox_id, agent_bus_mode_id, agent_bus_release_id,
};
use crate::messages::escape_control;
use crate::model::{
    AgentChannelsModel, BusList, ChannelAction, ConversationThread, MAILBOX_MODES, bus_sender,
};
use crate::molecules::{
    Segment, centred_empty_state, label_actions_row, option_row, segmented_control, titled_section,
};
use crate::theme::ThemeStyle;

type Handler = ActionHandler<ChannelAction>;

fn principal_name(mailboxes: &[BusMailbox], principal: &BusPrincipalId) -> String {
    match mailboxes.iter().find(|mailbox| mailbox.principal_id == *principal) {
        Some(mailbox) => copy::bus_mailbox_name(mailbox.kind).to_owned(),
        None => escape_control(&principal.0),
    }
}

fn receipt_line(mailboxes: &[BusMailbox], receipt: &BusConversationReceipt) -> String {
    let state = copy::bus_delivery_state(receipt.state);
    let recipient = principal_name(mailboxes, &receipt.recipient);
    let line = format!("{recipient}{}{state}", symbols::AGENT_CHANNELS_SEPARATOR);
    match &receipt.refusal_reason {
        Some(reason) => {
            format!("{line}{}{}", symbols::AGENT_CHANNELS_LABEL_SEPARATOR, escape_control(reason))
        }
        None => line,
    }
}

fn thread_rows(mailboxes: &[BusMailbox], thread: &ConversationThread<'_>) -> Div {
    v_flex()
        .gap_2()
        .child(meta_text(thread.title.clone()))
        .children(thread.entries.iter().map(|entry| message_row(mailboxes, entry)))
}

fn message_row(mailboxes: &[BusMailbox], entry: &BusConversationEntry) -> Div {
    let message = &entry.message;
    let from_human = message.provenance == BusProvenance::Human;
    let tone = if from_human { BadgeTone::Accent } else { BadgeTone::Neutral };
    let sender = match from_human {
        true => bus_sender(entry),
        false => principal_name(mailboxes, &message.sender),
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
        .children(entry.receipts.iter().map(|receipt| meta_text(receipt_line(mailboxes, receipt))))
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
            reason: None,
        })
        .collect();
    label_actions_row(
        agent_bus_mailbox_id(&principal.0),
        copy::bus_mailbox_name(mailbox.kind),
        &copy::ABOUT_ROW_AGENT_MAILBOX,
        [segmented_control(segments).into_any_element()],
    )
}

fn held_row(
    mailboxes: &[BusMailbox],
    principal: &BusPrincipalId,
    row: &BusDeliverySummary,
    on_action: &Handler,
) -> Div {
    let sender = principal_name(mailboxes, &row.sender);
    let release = ChannelAction::Release(principal.clone(), row.id.clone());
    option_row(
        format!("{}{}{sender}", copy::bus_kind(row.kind), symbols::AGENT_CHANNELS_SEPARATOR),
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
    let snapshot = model.bus_snapshot();
    let mailboxes = snapshot.map_or(&[][..], |snapshot| &snapshot.mailboxes);
    let held: Vec<Div> = snapshot
        .into_iter()
        .flat_map(|snapshot| &snapshot.held)
        .flat_map(|(principal, rows)| {
            rows.iter().map(move |row| held_row(mailboxes, principal, row, on_action))
        })
        .collect();
    let held = (!held.is_empty())
        .then(|| titled_section(copy::AGENT_BUS_HELD, [], held, copy::AGENT_BUS_EMPTY));
    let older = snapshot.is_some_and(|snapshot| snapshot.more_conversation).then(|| {
        secondary_button(
            AGENT_BUS_OLDER_ID,
            copy::AGENT_BUS_LOAD_OLDER,
            action_click(on_action, ChannelAction::LoadMore(BusList::Conversation)),
        )
        .into_any_element()
    });
    let history = v_flex()
        .flex_1()
        .min_h_0()
        .scroll_y(AGENT_BUS_PANEL_SELECTOR)
        .gap_3()
        .children(model.thread_selected().then(|| {
            secondary_button(
                crate::element_ids::AGENT_BUS_ALL_THREADS_ID,
                copy::AGENT_BUS_ALL_THREADS,
                action_click(on_action, ChannelAction::AllThreads),
            )
        }))
        .child(titled_section(
            copy::COMMON_CONVERSATION,
            older,
            model.threads().iter().map(|thread| thread_rows(mailboxes, thread)),
            copy::AGENT_BUS_EMPTY,
        ))
        .child(titled_section(
            copy::AGENT_BUS_MAILBOXES,
            [],
            mailboxes.iter().map(|mailbox| mailbox_row(mailbox, on_action)),
            copy::AGENT_BUS_EMPTY,
        ))
        .children(held)
        .children(snapshot.is_some_and(|snapshot| snapshot.more_held).then(|| {
            secondary_button(
                AGENT_BUS_HELD_MORE_ID,
                copy::COMMON_LOAD_MORE,
                action_click(on_action, ChannelAction::LoadMore(BusList::Held)),
            )
        }));
    let steer_row =
        h_flex().flex_none().gap_2().child(div().flex_1().child(name_input_field(steer))).child(
            button(
                ButtonKind::Primary,
                AGENT_BUS_STEER_SEND_ID,
                copy::COMMON_SEND,
                action_press_if(model.draft_ready(), on_action, ChannelAction::SendSteer),
            ),
        );
    v_flex()
        .debug_selector(|| AGENT_BUS_PANEL_SELECTOR.to_owned())
        .size_full()
        .p_3()
        .gap_3()
        .child(history)
        .child(steer_row)
        .into_any_element()
}
