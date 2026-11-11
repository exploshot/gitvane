use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, px, rgb};

use crate::atoms::{IconButtonKind, IconName, icon_button};
use crate::copy;
use crate::element_ids::{SIDEBAR_HEADER_SELECTOR, SIDEBAR_NEW_BRANCH_ID, SIDEBAR_TOGGLE_ID};
use crate::theme;

pub fn sidebar_header(
    name: Option<&str>,
    collapsed: bool,
    can_create_branch: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_new_branch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let (chevron, label) = if collapsed {
        (IconName::ChevronRight, copy::SIDEBAR_EXPAND)
    } else {
        (IconName::ChevronLeft, copy::SIDEBAR_COLLAPSE)
    };
    div()
        .debug_selector(|| SIDEBAR_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SIDEBAR_HEADER_GAP_PX))
        .h(px(theme::SIDEBAR_HEADER_HEIGHT_PX))
        .px(px(theme::SIDEBAR_HEADER_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(icon_button(
            SIDEBAR_TOGGLE_ID,
            chevron,
            label,
            IconButtonKind::Compact { enabled: true },
            on_toggle,
        ))
        .when(!collapsed, |header| {
            header
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(theme::SIDEBAR_NAME_TEXT_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .children(name.map(|name| SharedString::from(name.to_owned()))),
                )
                .child(icon_button(
                    SIDEBAR_NEW_BRANCH_ID,
                    IconName::Plus,
                    copy::SIDEBAR_NEW_BRANCH,
                    IconButtonKind::Compact { enabled: can_create_branch },
                    on_new_branch,
                ))
        })
}
