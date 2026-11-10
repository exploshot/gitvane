use chrono::Local;
use gpui::prelude::*;
use gpui::{Div, Entity, FocusHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    BadgeTone, IconName, action_button, icon, pressable, text_action, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    MESSAGE_ACTION_ID, MESSAGE_CLEAR_ID, MESSAGE_CLEAR_SELECTOR, MESSAGE_COPY_ID,
    MESSAGE_DISMISS_ID, MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, message_action_selector,
    message_copy_selector, message_count_selector, message_dismiss_selector,
    message_entry_selector, message_time_selector,
};
use crate::messages::MessageCentre;
use crate::model::MessageRow;
use crate::model::times::message_label;
use crate::theme;

fn entry_row(row: &MessageRow, centre: &Entity<MessageCentre>) -> Div {
    let id = row.head.id;
    let members = row.members.clone();
    let dismiss = centre.clone();
    let copy_source = centre.clone();
    let selector = message_entry_selector(id);
    let dismiss_selector = message_dismiss_selector(id);
    let copy_selector = message_copy_selector(id);
    let time_selector = message_time_selector(id);
    let count_selector = message_count_selector(id);
    let count = row.count();
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(IconName::TriangleAlert, BadgeTone::from(row.head.severity).color()))
                .child(div().flex_1().min_w_0().child(row.head.summary.clone()))
                .children((count > 1).then(|| {
                    div()
                        .debug_selector(move || count_selector)
                        .font_family(theme::MONO_FONT_FAMILY)
                        .text_color(rgb(theme::palette().text_muted))
                        .child(SharedString::from(format!("{count}{}", copy::REPEAT_SUFFIX)))
                }))
                .child(
                    pressable(
                        div().debug_selector(move || dismiss_selector),
                        (MESSAGE_DISMISS_ID, id as usize),
                        true,
                        move |_, _, cx| {
                            dismiss.update(cx, |centre, cx| centre.dismiss_entries(&members, cx))
                        },
                    )
                    .tooltip(text_tooltip(copy::DISMISS_MESSAGE))
                    .child(icon(IconName::X, theme::palette().text_muted)),
                ),
        )
        .children(row.head.detail.clone().filter(|detail| *detail != row.head.summary).map(
            |detail| {
                div()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .text_xs()
                    .text_color(rgb(theme::palette().text_muted))
                    .child(detail)
            },
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(rgb(theme::palette().text_muted))
                .child(
                    div()
                        .debug_selector(move || time_selector)
                        .child(message_label(row.head.at, &Local)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(row.head.action.clone().map(|action| {
                            div().debug_selector(move || message_action_selector(id)).child(
                                action_button(
                                    (MESSAGE_ACTION_ID, id as usize),
                                    action.label(),
                                    true,
                                    move |_, window, cx| action.run(window, cx),
                                ),
                            )
                        }))
                        .child(div().debug_selector(move || copy_selector).child(text_action(
                            (MESSAGE_COPY_ID, id as usize),
                            copy::COPY_DETAIL,
                            true,
                            move |_, _, cx| {
                                copy_source.update(cx, |centre, cx| centre.copy_detail(id, cx))
                            },
                        ))),
                ),
        )
}

pub fn message_list(
    rows: &[MessageRow],
    centre: &Entity<MessageCentre>,
    panel_focus: &FocusHandle,
) -> Stateful<Div> {
    let clear = centre.clone();
    let refocus = panel_focus.clone();
    div()
        .id(MESSAGE_LIST_ID)
        .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(theme::MESSAGE_LIST_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::palette().text_muted))
                        .child(copy::MESSAGES_TITLE),
                )
                .children((!rows.is_empty()).then(|| {
                    div().debug_selector(|| MESSAGE_CLEAR_SELECTOR.to_owned()).child(action_button(
                        MESSAGE_CLEAR_ID,
                        copy::CLEAR_ALL,
                        true,
                        move |_, window, cx| {
                            clear.update(cx, |centre, cx| centre.clear(cx));
                            window.focus(&refocus, cx);
                        },
                    ))
                })),
        )
        .children(rows.is_empty().then(|| div().child(copy::MESSAGES_EMPTY)))
        .children(rows.iter().map(|row| entry_row(row, centre)))
}
