use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, px, rgb};

use crate::atoms::{IconButtonKind, IconName, TooltipExt, icon_button, ignore_click};
use crate::copy;
use crate::element_ids::{
    SIDEBAR_FETCH_ALL_ID, SIDEBAR_HEADER_SELECTOR, SIDEBAR_MORE_ID, SIDEBAR_NAME_ID,
    SIDEBAR_NEW_BRANCH_ID, SIDEBAR_RAIL_HEAD_ID, SIDEBAR_RAIL_SELECTOR, SIDEBAR_RAIL_STASHES_ID,
    SIDEBAR_RAIL_WORKTREES_ID, SIDEBAR_TOGGLE_ID,
};
use crate::theme;

pub type HeaderClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub struct HeaderButton {
    pub on_click: Option<HeaderClick>,
}

pub struct SidebarHeader<'a> {
    pub name: Option<&'a str>,
    pub path: Option<&'a str>,
    pub collapsed: bool,
}

pub fn sidebar_header(
    view: SidebarHeader,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    new_branch: HeaderButton,
    fetch_all: HeaderButton,
    more: HeaderButton,
) -> Div {
    let SidebarHeader { name, path, collapsed } = view;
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
                        .id(SIDEBAR_NAME_ID)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(theme::SIDEBAR_NAME_TEXT_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when_some(path, |name, path| {
                            name.hint(SharedString::from(path.to_owned()))
                        })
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
    button: HeaderButton,
) -> impl IntoElement {
    match button.on_click {
        Some(on_click) => {
            icon_button(id, name, label, IconButtonKind::Compact { enabled: true }, on_click)
        }
        None => {
            icon_button(id, name, label, IconButtonKind::Compact { enabled: false }, ignore_click)
        }
    }
}

pub fn sidebar_rail(
    reveal_head: HeaderButton,
    stashes: HeaderButton,
    worktrees: HeaderButton,
) -> Div {
    div()
        .debug_selector(|| SIDEBAR_RAIL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(theme::SIDEBAR_HEADER_GAP_PX))
        .py(px(theme::SIDEBAR_HEADER_PADDING_X_PX))
        .child(header_button(
            SIDEBAR_RAIL_HEAD_ID,
            IconName::GitBranch,
            copy::SIDEBAR_REVEAL_HEAD,
            reveal_head,
        ))
        .child(header_button(
            SIDEBAR_RAIL_STASHES_ID,
            IconName::Archive,
            copy::SECTION_STASHES,
            stashes,
        ))
        .child(header_button(
            SIDEBAR_RAIL_WORKTREES_ID,
            IconName::FolderTree,
            copy::SECTION_WORKTREES,
            worktrees,
        ))
}
