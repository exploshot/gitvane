use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, px, rgb};

use crate::atoms::{IconButtonKind, IconName, icon_button};
use crate::copy;
use crate::element_ids::{
    SIDEBAR_FETCH_ALL_ID, SIDEBAR_HEADER_SELECTOR, SIDEBAR_NEW_BRANCH_ID, SIDEBAR_SETTINGS_ID,
    SIDEBAR_TOGGLE_ID,
};
use crate::theme;

pub type HeaderClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub struct HeaderButton {
    pub enabled: bool,
    pub on_click: HeaderClick,
}

pub fn sidebar_header(
    name: Option<&str>,
    collapsed: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    new_branch: HeaderButton,
    fetch_all: HeaderButton,
    settings: HeaderButton,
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
                .child(header_button(
                    SIDEBAR_FETCH_ALL_ID,
                    IconName::Download,
                    copy::SIDEBAR_FETCH_ALL,
                    fetch_all,
                ))
                .child(header_button(
                    SIDEBAR_NEW_BRANCH_ID,
                    IconName::Plus,
                    copy::SIDEBAR_NEW_BRANCH,
                    new_branch,
                ))
                .child(header_button(
                    SIDEBAR_SETTINGS_ID,
                    IconName::Settings,
                    copy::SIDEBAR_SETTINGS,
                    settings,
                ))
        })
}

fn header_button(
    id: &'static str,
    name: IconName,
    label: &'static str,
    button: HeaderButton,
) -> impl IntoElement {
    icon_button(
        id,
        name,
        label,
        IconButtonKind::Compact { enabled: button.enabled },
        button.on_click,
    )
}
