use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, action_click, icon, icon_button, pressable,
    text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    NAV_BACK_ID, NAV_FORWARD_ID, SOURCE_CLONE_ID, SOURCE_MENU_ID, SOURCE_OPEN_ID, SOURCE_REMOTE_ID,
    TAB_DASHBOARD_ID, TAB_MENU_DASHBOARD_ID, TAB_MENU_ID, TAB_MENU_REPOSITORY_ID, TAB_NEW_ID,
    TAB_REPOSITORY_ID,
};
use crate::model::{ChromeAction, ShellEntry, ShellEntryKind, TabStatus};
use crate::molecules::{
    DropdownAlign, WindowControlHandler, WorkspaceTab, dropdown_host, menu_row, split_button,
    window_controls, workspace_tab,
};
use crate::theme;

pub struct RepositoryTab {
    pub label: SharedString,
    pub status: TabStatus,
}

pub struct TabStrip<'a> {
    pub entries: &'a [ShellEntry],
    pub repository: Option<RepositoryTab>,
    pub maximized: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub tab_menu_open: bool,
    pub source_menu_open: bool,
}

struct Tab {
    entry: ShellEntry,
    id: &'static str,
    menu_id: &'static str,
    icon: IconName,
    label: SharedString,
    status: Option<TabStatus>,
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
                status: None,
            }),
            ShellEntryKind::Repository => props.repository.as_ref().map(|repository| Tab {
                entry: *entry,
                id: TAB_REPOSITORY_ID,
                menu_id: TAB_MENU_REPOSITORY_ID,
                icon: IconName::Folder,
                label: repository.label.clone(),
                status: Some(repository.status.clone()),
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
            copy::NAV_BACK,
            IconButtonKind::Chrome { enabled: props.can_go_back },
            action_click(on_action, ChromeAction::Back),
        ))
        .child(icon_button(
            NAV_FORWARD_ID,
            IconName::ChevronRight,
            copy::NAV_FORWARD,
            IconButtonKind::Chrome { enabled: props.can_go_forward },
            action_click(on_action, ChromeAction::Forward),
        ))
}

fn overflow(tabs: &[Tab], open: bool, on_action: &ActionHandler<ChromeAction>) -> Div {
    let panel = open.then(|| {
        div()
            .flex()
            .flex_col()
            .children(tabs.iter().map(|tab| {
                let id = tab.menu_id;
                div().debug_selector(move || id.to_owned()).child(menu_row(
                    id,
                    tab.label.clone(),
                    true,
                    false,
                    action_click(on_action, ChromeAction::Select(tab.entry.page)),
                ))
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        icon_button(
            TAB_MENU_ID,
            IconName::Ellipsis,
            copy::TAB_MENU,
            IconButtonKind::Chrome { enabled: true },
            action_click(on_action, ChromeAction::ToggleTabMenu),
        ),
        panel,
        theme::TAB_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(ChromeAction::DismissTabMenu, cx),
    )
}

fn source_menu(open: bool, on_action: &ActionHandler<ChromeAction>) -> Option<AnyElement> {
    let rows = [
        (SOURCE_REMOTE_ID, copy::SOURCE_REMOTE, ChromeAction::OpenRemoteConnect),
        (SOURCE_CLONE_ID, copy::SOURCE_CLONE, ChromeAction::OpenClone),
    ];
    open.then(|| {
        div()
            .flex()
            .flex_col()
            .p(px(theme::MENU_PADDING_PX))
            .children(rows.into_iter().map(|(id, label, action)| {
                div().debug_selector(move || id.to_owned()).child(menu_row(
                    id,
                    label,
                    true,
                    false,
                    action_click(on_action, action),
                ))
            }))
            .into_any_element()
    })
}

fn open_button(open: bool, on_action: &ActionHandler<ChromeAction>) -> Div {
    let palette = theme::palette();
    let primary = pressable(
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(theme::CHROME_BUTTON_PX))
            .bg(rgb(palette.surface_raised))
            .text_sm()
            .child(icon(IconName::Folder, palette.text_secondary))
            .child(copy::SOURCE_OPEN),
        SOURCE_OPEN_ID,
        true,
        action_click(on_action, ChromeAction::OpenRepository),
    )
    .debug_selector(|| SOURCE_OPEN_ID.to_owned());
    let chevron = pressable(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::SPLIT_CHEVRON_WIDTH_PX))
            .h(px(theme::CHROME_BUTTON_PX))
            .bg(rgb(palette.surface_raised))
            .child(icon(IconName::ChevronDown, palette.text_secondary)),
        SOURCE_MENU_ID,
        true,
        action_click(on_action, ChromeAction::ToggleSourceMenu),
    )
    .debug_selector(|| SOURCE_MENU_ID.to_owned())
    .tooltip(text_tooltip(copy::SOURCE_MENU));
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        split_button(primary, chevron),
        source_menu(open, on_action),
        theme::SOURCE_MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(ChromeAction::DismissSourceMenu, cx),
    )
}

pub fn tab_strip(
    props: TabStrip,
    on_action: &ActionHandler<ChromeAction>,
    on_window: &WindowControlHandler,
) -> Div {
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
                    status: tab.status.clone(),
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
        .child(overflow(&tabs, props.tab_menu_open, on_action))
        .child(strip)
        .child(icon_button(
            TAB_NEW_ID,
            IconName::Plus,
            copy::TAB_NEW,
            IconButtonKind::Chrome { enabled: true },
            action_click(on_action, ChromeAction::OpenRepository),
        ))
        .child(open_button(props.source_menu_open, on_action))
        .when(theme::WINDOW_CONTROLS_VISIBLE, |strip| {
            strip.child(window_controls(props.maximized, on_window))
        })
}
