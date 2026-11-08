use std::path::Path;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{BadgeTone, badge, pressable};
use crate::copy;
use crate::element_ids::{
    FOOTER_BADGE_SELECTOR, FOOTER_MESSAGES_ID, FOOTER_MESSAGES_SELECTOR, FOOTER_SHORTCUTS_ID,
    FOOTER_SHORTCUTS_SELECTOR, STATUS_BAR_SELECTOR,
};
use crate::theme;

pub struct StatusBarState {
    pub repository: SharedString,
    pub unread_messages: usize,
}

pub struct FooterWidgets {
    pub jobs: Option<Stateful<Div>>,
    pub profile_writer: Option<Div>,
    pub shortcuts_label: SharedString,
    pub open_shortcuts: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

pub fn repository_label(current: Option<&Path>) -> SharedString {
    match current {
        Some(path) => SharedString::from(path.display().to_string()),
        None => SharedString::from(copy::NO_REPOSITORY),
    }
}

pub fn status_bar(
    state: StatusBarState,
    widgets: FooterWidgets,
    toggle_messages: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let shortcuts_label =
        SharedString::from(format!("{} {}", widgets.shortcuts_label, copy::SHORTCUTS_LABEL));
    let messages = pressable(
        div().debug_selector(|| FOOTER_MESSAGES_SELECTOR.to_owned()).flex().items_center().gap_1(),
        FOOTER_MESSAGES_ID,
        true,
        toggle_messages,
    )
    .child(copy::MESSAGES_TRIGGER)
    .children((state.unread_messages > 0).then(|| {
        div()
            .debug_selector(|| FOOTER_BADGE_SELECTOR.to_owned())
            .child(badge(state.unread_messages.to_string(), BadgeTone::Danger))
    }));
    let shortcuts = pressable(
        div().debug_selector(|| FOOTER_SHORTCUTS_SELECTOR.to_owned()).flex_none(),
        FOOTER_SHORTCUTS_ID,
        true,
        widgets.open_shortcuts,
    )
    .font_family(theme::MONO_FONT_FAMILY)
    .child(shortcuts_label);
    div()
        .debug_selector(|| STATUS_BAR_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::STATUS_BAR_GAP_PX))
        .h(px(theme::STATUS_BAR_HEIGHT_PX))
        .px(px(theme::STATUS_BAR_PADDING_X_PX))
        .overflow_hidden()
        .whitespace_nowrap()
        .border_t_1()
        .border_color(rgb(theme::STATUS_BAR_BORDER))
        .bg(rgb(theme::PANEL_BACKGROUND))
        .text_size(px(theme::STATUS_BAR_TEXT_PX))
        .text_color(rgb(theme::TEXT_MUTED))
        .child(div().truncate().font_family(theme::MONO_FONT_FAMILY).child(state.repository))
        .child(messages)
        .children(widgets.jobs)
        .child(div().min_w_0().flex_1())
        .children(widgets.profile_writer)
        .child(div().font_family(theme::MONO_FONT_FAMILY).child(copy::ENCODING))
        .child(shortcuts)
}
