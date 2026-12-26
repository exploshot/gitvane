use crate::molecules::content_layout as layout;
use chrono::Local;
use gpui::prelude::*;
use gpui::{App, Div, Entity, FocusHandle, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{BadgeTone, ButtonKind, IconName, button, press, press_if, scroll_column};
use crate::copy;
use crate::element_ids::{
    MESSAGE_ACTION_ID, MESSAGE_BESIDE_ACTION_ID, MESSAGE_CLEAR_ID, MESSAGE_CLEAR_SELECTOR,
    MESSAGE_COPY_ID, MESSAGE_DISMISS_ID, MESSAGE_EMPTY_SELECTOR, MESSAGE_ENTRIES_ID,
    MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, message_action_selector, message_copy_selector,
    message_count_selector, message_dismiss_selector, message_entry_selector,
    message_time_selector,
};
use crate::messages::{MessageCentre, MessageSeverity, ToastAction};
use crate::model::MessageRow;
use crate::model::times::message_label;
use crate::molecules::{
    MessageCardProps, icon_empty_state, message_card, message_detail, message_dismiss,
    message_text, repeat_badge,
};
use crate::theme;

fn severity_color(severity: MessageSeverity) -> u32 {
    match severity {
        MessageSeverity::Error => BadgeTone::Danger.color(),
        MessageSeverity::Warning => BadgeTone::Warning.color(),
        MessageSeverity::Info => BadgeTone::Accent.color(),
    }
}

fn entry_row(row: &MessageRow, centre: &Entity<MessageCentre>, cx: &App) -> Div {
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
        .then(|| repeat_badge(count).debug_selector(move || count_selector).into_any_element())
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
    let footer = layout::inline(px(theme::SPACE_6_PX))
        .justify_between()
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(palette.text_muted))
        .child(
            div().debug_selector(move || time_selector).child(message_label(row.head.at, &Local)),
        )
        .child(
            layout::inline(px(theme::SPACE_6_PX))
                .children(
                    row.head
                        .action
                        .iter()
                        .flat_map(ToastAction::each)
                        .cloned()
                        .zip([MESSAGE_ACTION_ID, MESSAGE_BESIDE_ACTION_ID])
                        .map(|(action, element)| {
                            let (label, busy) = (action.shown_label(cx), action.busy(cx));
                            div()
                                .when(element == MESSAGE_ACTION_ID, |wrapper| {
                                    wrapper.debug_selector(move || message_action_selector(id))
                                })
                                .child(button(
                                    ButtonKind::Secondary,
                                    (element, id as usize),
                                    label,
                                    press_if(!busy, move |_, window, cx| action.run(window, cx)),
                                ))
                        }),
                )
                .child(div().debug_selector(move || message_copy_selector(id)).child(button(
                    ButtonKind::Secondary,
                    (MESSAGE_COPY_ID, id as usize),
                    copy::COPY_DETAIL,
                    press(move |_, _, cx| {
                        copy_source.update(cx, |centre, cx| centre.copy_detail(id, cx))
                    }),
                ))),
        )
        .into_any_element();
    message_card(MessageCardProps {
        severity_color: severity_color(row.head.severity),
        icon: row.head.severity.toast_kind().icon(),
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
    .rounded(px(theme::RADIUS_SM_PX))
    .px(px(theme::SPACE_4_PX))
    .py(px(theme::SPACE_6_PX))
}

pub fn message_list(
    rows: &[MessageRow],
    centre: &Entity<MessageCentre>,
    panel_focus: &FocusHandle,
    max_height_px: f32,
    cx: &App,
) -> Stateful<Div> {
    let clear = centre.clone();
    let refocus = panel_focus.clone();
    let palette = theme::palette();
    gpui_base::v_flex()
        .id(MESSAGE_LIST_ID)
        .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
        .max_h(px(max_height_px))
        .p(px(theme::SPACE_8_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(palette.text))
        .child(
            gpui_base::h_flex()
                .justify_between()
                .px(px(theme::SPACE_4_PX))
                .pb(px(theme::SPACE_6_PX))
                .child(
                    div()
                        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text_muted))
                        .child(SharedString::from(copy::MESSAGES_TITLE.to_uppercase())),
                )
                .children((!rows.is_empty()).then(|| {
                    div().debug_selector(|| MESSAGE_CLEAR_SELECTOR.to_owned()).child(button(
                        ButtonKind::Secondary,
                        MESSAGE_CLEAR_ID,
                        copy::CLEAR_ALL,
                        press(move |_, window, cx| {
                            clear.update(cx, |centre, cx| centre.clear(cx));
                            window.focus(&refocus, cx);
                        }),
                    ))
                })),
        )
        .child(
            scroll_column(MESSAGE_ENTRIES_ID)
                .children(rows.is_empty().then(|| {
                    icon_empty_state(
                        IconName::MessageSquare,
                        copy::MESSAGES_EMPTY,
                        MESSAGE_EMPTY_SELECTOR,
                    )
                }))
                .child(
                    layout::column(px(theme::SPACE_HAIRLINE_PX))
                        .children(rows.iter().map(|row| entry_row(row, centre, cx))),
                ),
        )
}
