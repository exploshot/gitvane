use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, IconName, action_click, icon, icon_button, pressable};
use crate::copy;
use crate::element_ids::{
    NAV_BACK_ID, NAV_FORWARD_ID, SOURCE_CLONE_ID, SOURCE_MENU_ID, SOURCE_OPEN_ID, SOURCE_REMOTE_ID,
    TAB_DASHBOARD_ID, TAB_MENU_DASHBOARD_ID, TAB_MENU_ID, TAB_MENU_REPOSITORY_ID, TAB_NEW_ID,
    TAB_REPOSITORY_ID,
};
use crate::model::{ChromeAction, ChromeMenu, ShellEntry, ShellEntryKind};
use crate::molecules::{WorkspaceTab, dropdown_host, dropdown_panel, menu_row, workspace_tab};
use crate::theme;

pub struct TabStrip<'a> {
    pub entries: &'a [ShellEntry],
    pub repository_label: Option<SharedString>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub menu: Option<ChromeMenu>,
}

struct Tab {
    entry: ShellEntry,
    id: &'static str,
    menu_id: &'static str,
    icon: IconName,
    label: SharedString,
}

fn tabs(props: &TabStrip) -> Vec<Tab> {
    props
        .entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ShellEntryKind::Dashboard => Some(Tab {
                entry: *entry,
                id: TAB_DASHBOARD_ID,
                menu_id: TAB_MENU_DASHBOARD_ID,
                icon: IconName::House,
                label: SharedString::from(copy::TAB_DASHBOARD),
            }),
            ShellEntryKind::Repository => props.repository_label.clone().map(|label| Tab {
                entry: *entry,
                id: TAB_REPOSITORY_ID,
                menu_id: TAB_MENU_REPOSITORY_ID,
                icon: IconName::Folder,
                label,
            }),
        })
        .collect()
}

fn navigation(props: &TabStrip, on_action: &ActionHandler<ChromeAction>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::NAV_GAP_PX))
        .child(icon_button(
            NAV_BACK_ID,
            IconName::ChevronLeft,
            props.can_go_back,
            action_click(on_action, ChromeAction::Back),
        ))
        .child(icon_button(
            NAV_FORWARD_ID,
            IconName::ChevronRight,
            props.can_go_forward,
            action_click(on_action, ChromeAction::Forward),
        ))
}

fn overflow(tabs: &[Tab], open: bool, on_action: &ActionHandler<ChromeAction>) -> Div {
    let panel = open.then(|| {
        dropdown_panel(tabs.iter().map(|tab| {
            let id = tab.menu_id;
            div().debug_selector(move || id.to_owned()).child(menu_row(
                id,
                tab.label.clone(),
                true,
                false,
                action_click(on_action, ChromeAction::Select(tab.entry.page)),
            ))
        }))
    });
    dropdown_host(
        icon_button(
            TAB_MENU_ID,
            IconName::Ellipsis,
            true,
            action_click(on_action, ChromeAction::Toggle(ChromeMenu::Tabs)),
        ),
        panel,
        theme::TAB_MENU_WIDTH_PX,
        false,
    )
}

fn source_group(open: bool, on_action: &ActionHandler<ChromeAction>) -> Div {
    let palette = theme::palette();
    let panel = open.then(|| {
        dropdown_panel([
            div().debug_selector(|| SOURCE_REMOTE_ID.to_owned()).child(menu_row(
                SOURCE_REMOTE_ID,
                copy::SOURCE_REMOTE,
                false,
                false,
                |_, _, _| {},
            )),
            div().debug_selector(|| SOURCE_CLONE_ID.to_owned()).child(menu_row(
                SOURCE_CLONE_ID,
                copy::SOURCE_CLONE,
                false,
                false,
                |_, _, _| {},
            )),
        ])
    });
    let chevron = dropdown_host(
        pressable(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .w(px(theme::SPLIT_CHEVRON_WIDTH_PX))
                .border_l_1()
                .border_color(rgb(palette.border))
                .child(icon(IconName::ChevronDown, palette.text_secondary)),
            SOURCE_MENU_ID,
            true,
            action_click(on_action, ChromeAction::Toggle(ChromeMenu::Source)),
        )
        .debug_selector(|| SOURCE_MENU_ID.to_owned()),
        panel,
        theme::SOURCE_MENU_WIDTH_PX,
        true,
    )
    .h_full();
    div()
        .flex()
        .flex_none()
        .items_stretch()
        .h(px(theme::CHROME_BUTTON_PX))
        .rounded(px(theme::CHROME_RADIUS_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_raised))
        .child(
            pressable(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .text_sm()
                    .child(icon(IconName::Folder, palette.text_secondary))
                    .child(copy::SOURCE_OPEN),
                SOURCE_OPEN_ID,
                true,
                action_click(on_action, ChromeAction::OpenRepository),
            )
            .debug_selector(|| SOURCE_OPEN_ID.to_owned()),
        )
        .child(chevron)
}

pub fn tab_strip(props: TabStrip, on_action: &ActionHandler<ChromeAction>) -> Div {
    let tabs = tabs(&props);
    let strip = tabs.iter().fold(
        div().flex().flex_1().min_w_0().gap(px(theme::TAB_GAP_PX)).overflow_x_hidden(),
        |strip, tab| {
            strip.child(workspace_tab(
                WorkspaceTab {
                    id: tab.id,
                    icon: tab.icon,
                    label: tab.label.clone(),
                    current: tab.entry.selected,
                    repository: tab.entry.kind == ShellEntryKind::Repository,
                },
                action_click(on_action, ChromeAction::Select(tab.entry.page)),
                action_click(on_action, ChromeAction::CloseRepository),
            ))
        },
    );
    div()
        .flex()
        .items_center()
        .gap(px(theme::TOPBAR_GAP_PX))
        .flex_none()
        .h(px(theme::TITLEBAR_HEIGHT_PX))
        .pl(px(theme::TITLEBAR_INSET_PX))
        .pr(px(theme::TOPBAR_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(navigation(&props, on_action))
        .child(overflow(&tabs, props.menu == Some(ChromeMenu::Tabs), on_action))
        .child(strip)
        .child(icon_button(
            TAB_NEW_ID,
            IconName::Plus,
            true,
            action_click(on_action, ChromeAction::OpenRepository),
        ))
        .child(source_group(props.menu == Some(ChromeMenu::Source), on_action))
}
