use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, px, rgb};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, TooltipExt, icon_button, press};
use crate::copy;
use crate::element_ids::{
    SIDEBAR_HEADER_SELECTOR, SIDEBAR_MORE_ID, SIDEBAR_NAME_ID, SIDEBAR_NEW_BRANCH_ID,
    SIDEBAR_RAIL_HEAD_ID, SIDEBAR_RAIL_SELECTOR, SIDEBAR_TOGGLE_ID,
};
use crate::theme;

pub struct SidebarHeader<'a> {
    pub name: Option<&'a str>,
    pub path: Option<&'a str>,
    pub collapsed: bool,
}

pub fn sidebar_header(
    view: SidebarHeader,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    new_branch: Option<ClickHandler>,
    more: Option<ClickHandler>,
) -> Div {
    let SidebarHeader { name, path, collapsed } = view;
    let (chevron, label) = if collapsed {
        (IconName::ChevronRight, copy::SIDEBAR_EXPAND)
    } else {
        (IconName::ChevronLeft, copy::SIDEBAR_COLLAPSE)
    };
    layout::inline(px(theme::SPACE_4_PX))
        .debug_selector(|| SIDEBAR_HEADER_SELECTOR.to_owned())
        .flex_none()
        .h(px(theme::sized(theme::SIDEBAR_HEADER_HEIGHT_PX)))
        .px(px(theme::CHIP_GAP_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(icon_button(
            SIDEBAR_TOGGLE_ID,
            chevron,
            label,
            IconButtonKind::Compact,
            press(on_toggle),
        ))
        .when(!collapsed, |header| {
            header
                .child(
                    layout::flexible()
                        .id(SIDEBAR_NAME_ID)
                        .truncate()
                        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when_some(path, |name, path| {
                            name.hint(SharedString::from(copy::home_relative(path)))
                        })
                        .children(name.map(|name| SharedString::from(name.to_owned()))),
                )
                .child(header_button(
                    SIDEBAR_NEW_BRANCH_ID,
                    IconName::Plus,
                    copy::SIDEBAR_NEW_BRANCH,
                    new_branch,
                ))
                .child(header_button(
                    SIDEBAR_MORE_ID,
                    IconName::Ellipsis,
                    copy::SIDEBAR_MORE_ACTIONS,
                    more,
                ))
        })
}

fn header_button(
    id: &'static str,
    name: IconName,
    label: &'static str,
    on_click: Option<ClickHandler>,
) -> impl IntoElement {
    icon_button(id, name, label, IconButtonKind::Compact, on_click)
}

pub fn sidebar_rail(reveal_head: Option<ClickHandler>) -> Div {
    layout::column(px(theme::SPACE_4_PX))
        .debug_selector(|| SIDEBAR_RAIL_SELECTOR.to_owned())
        .flex_none()
        .items_center()
        .py(px(theme::CHIP_GAP_PX))
        .child(header_button(
            SIDEBAR_RAIL_HEAD_ID,
            IconName::GitBranch,
            copy::SIDEBAR_REVEAL_HEAD,
            reveal_head,
        ))
}
