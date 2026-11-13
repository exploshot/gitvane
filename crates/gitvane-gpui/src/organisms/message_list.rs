use chrono::Local;
use gpui::prelude::*;
use gpui::{Div, Entity, FocusHandle, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{BadgeTone, IconName, compact_button};
use crate::copy;
use crate::element_ids::{
    MESSAGE_ACTION_ID, MESSAGE_CLEAR_ID, MESSAGE_CLEAR_SELECTOR, MESSAGE_COPY_ID,
    MESSAGE_DISMISS_ID, MESSAGE_EMPTY_SELECTOR, MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR,
    message_action_selector, message_copy_selector, message_count_selector,
    message_dismiss_selector, message_entry_selector, message_time_selector,
};
use crate::messages::{MessageCentre, MessageSeverity};
use crate::model::MessageRow;
use crate::model::times::message_label;
use crate::molecules::{
    MessageCardProps, icon_empty_state, message_card, message_detail, message_dismiss, message_text,
};
use crate::theme;

fn severity_color(severity: MessageSeverity) -> u32 {
    match severity {
        MessageSeverity::Error => BadgeTone::Danger.color(),
        MessageSeverity::Warning => BadgeTone::Warning.color(),
        MessageSeverity::Info => BadgeTone::Accent.color(),
    }
}

fn severity_icon(severity: MessageSeverity) -> IconName {
    match severity {
        MessageSeverity::Error => IconName::CircleX,
        MessageSeverity::Warning => IconName::TriangleAlert,
        MessageSeverity::Info => IconName::Info,
    }
}

fn entry_row(row: &MessageRow, centre: &Entity<MessageCentre>) -> Div {
    let palette = theme::palette();
    let id = row.head.id;
    let members = row.members.clone();
    let dismiss = centre.clone();
    let copy_source = centre.clone();
    let selector = message_entry_selector(id);
    let time_selector = message_time_selector(id);
    let count_selector = message_count_selector(id);
    let count = row.count();
    let source = row.head.source_line();
    let bare_source = row.head.source;
    let summary = row.head.summary.clone();
    let header_extra = (count > 1)
        .then(|| {
            div()
                .debug_selector(move || count_selector)
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.text_muted))
                .child(SharedString::from(format!("{count}{}", copy::REPEAT_SUFFIX)))
                .into_any_element()
        })
        .into_iter()
        .collect();
    let summary_text = (summary.as_ref() != source.as_ref() && summary.as_ref() != bare_source)
        .then(|| message_text(summary.clone()).into_any_element());
    let detail_text = row
        .head
        .detail
        .clone()
        .filter(|detail| {
            detail.as_ref() != summary.as_ref()
                && detail.as_ref() != source.as_ref()
                && detail.as_ref() != bare_source
        })
        .map(|detail| message_detail(detail).into_any_element());
    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(theme::MESSAGE_ROW_HEAD_GAP_PX))
        .text_size(px(theme::MESSAGE_META_TEXT_PX))
        .text_color(rgb(palette.text_muted))
        .child(
            div().debug_selector(move || time_selector).child(message_label(row.head.at, &Local)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::MESSAGE_ROW_HEAD_GAP_PX))
                .children(row.head.action.clone().map(|action| {
                    div().debug_selector(move || message_action_selector(id)).child(compact_button(
                        (MESSAGE_ACTION_ID, id as usize),
                        action.label(),
                        true,
                        move |_, window, cx| action.run(window, cx),
                    ))
                }))
                .child(div().debug_selector(move || message_copy_selector(id)).child(
                    compact_button(
                        (MESSAGE_COPY_ID, id as usize),
                        copy::COPY_DETAIL,
                        true,
                        move |_, _, cx| {
                            copy_source.update(cx, |centre, cx| centre.copy_detail(id, cx))
                        },
                    ),
                )),
        )
        .into_any_element();
    message_card(MessageCardProps {
        severity_color: severity_color(row.head.severity),
        icon: severity_icon(row.head.severity),
        headline: source,
        headline_weight: FontWeight::SEMIBOLD,
        header_extra,
        dismiss: message_dismiss(
            (MESSAGE_DISMISS_ID, id as usize),
            message_dismiss_selector(id),
            copy::DISMISS_MESSAGE,
            move |_, _, cx| dismiss.update(cx, |centre, cx| centre.dismiss_entries(&members, cx)),
        ),
        body: summary_text.into_iter().chain(detail_text).collect(),
        footer: Some(footer),
    })
    .debug_selector(move || selector)
    .rounded(px(theme::MESSAGE_ROW_RADIUS_PX))
    .px(px(theme::MESSAGE_ROW_PADDING_X_PX))
    .py(px(theme::MESSAGE_ROW_PADDING_Y_PX))
}

pub fn message_list(
    rows: &[MessageRow],
    centre: &Entity<MessageCentre>,
    panel_focus: &FocusHandle,
    max_height_px: f32,
) -> Stateful<Div> {
    let clear = centre.clone();
    let refocus = panel_focus.clone();
    let palette = theme::palette();
    div()
        .id(MESSAGE_LIST_ID)
        .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(max_height_px))
        .overflow_y_scroll()
        .p(px(theme::MESSAGE_PANEL_PADDING_PX))
        .text_size(px(theme::MESSAGE_TEXT_PX))
        .text_color(rgb(palette.text))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(theme::MESSAGE_HEADER_PADDING_X_PX))
                .pb(px(theme::MESSAGE_HEADER_PADDING_BOTTOM_PX))
                .child(
                    div()
                        .text_size(px(theme::SECTION_HEADER_TEXT_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_muted))
                        .child(SharedString::from(copy::MESSAGES_TITLE.to_uppercase())),
                )
                .children((!rows.is_empty()).then(|| {
                    div().debug_selector(|| MESSAGE_CLEAR_SELECTOR.to_owned()).child(
                        compact_button(
                            MESSAGE_CLEAR_ID,
                            copy::CLEAR_ALL,
                            true,
                            move |_, window, cx| {
                                clear.update(cx, |centre, cx| centre.clear(cx));
                                window.focus(&refocus, cx);
                            },
                        ),
                    )
                })),
        )
        .children(rows.is_empty().then(|| {
            icon_empty_state(IconName::MessageSquare, copy::MESSAGES_EMPTY, MESSAGE_EMPTY_SELECTOR)
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::MESSAGE_LIST_GAP_PX))
                .children(rows.iter().map(|row| entry_row(row, centre))),
        )
}
