use std::path::Path;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::pressable;
use crate::copy;
use crate::element_ids::{FOOTER_SHORTCUTS_ID, FOOTER_SHORTCUTS_SELECTOR, STATUS_BAR_SELECTOR};
use crate::model::{FooterBranch, FooterHead};
use crate::molecules::{ahead_behind, branch_chip};
use crate::theme;

pub struct StatusBarState {
    pub repository: SharedString,
    pub branch: Option<FooterBranch>,
    pub messages: AnyElement,
}

pub fn repository_label(current: Option<&Path>) -> SharedString {
    match current {
        Some(path) => SharedString::from(path.display().to_string()),
        None => SharedString::from(copy::NO_REPOSITORY),
    }
}

fn branch_location(branch: &FooterBranch) -> Div {
    let head = match &branch.head {
        FooterHead::Branch(name) => Some(branch_chip(name.clone())),
        FooterHead::Detached => {
            Some(div().font_family(theme::MONO_FONT_FAMILY).child(copy::DETACHED_HEAD))
        }
        FooterHead::Unborn => None,
    };
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(theme::STATUS_BAR_GAP_PX))
        .children(head)
        .child(ahead_behind(branch))
}

pub fn status_bar(state: StatusBarState) -> Div {
    let shortcuts_label =
        SharedString::from(format!("{} {}", copy::SHORTCUTS_CHORD, copy::SHORTCUTS_LABEL));
    let location = match state.branch {
        Some(branch) => branch_location(&branch),
        None => div().truncate().font_family(theme::MONO_FONT_FAMILY).child(state.repository),
    };
    // see NGG-2313
    let shortcuts = pressable(
        div().debug_selector(|| FOOTER_SHORTCUTS_SELECTOR.to_owned()).flex_none(),
        FOOTER_SHORTCUTS_ID,
        false,
        |_, _, _| {},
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
        .child(location)
        .child(state.messages)
        .child(div().min_w_0().flex_1())
        .child(div().font_family(theme::MONO_FONT_FAMILY).child(copy::ENCODING))
        .child(shortcuts)
}
