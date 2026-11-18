use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, div, px, rgb};
use shared_types::provider::ProviderKind;

use crate::atoms::{
    ActionHandler, IconName, action_click, avatar, control_chrome, pressable, provider_icon,
    rail_item, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_MANAGE_ID, RAIL_ACCOUNT_ID, RAIL_AGENTS_ID, RAIL_DASHBOARD_ID, RAIL_FEEDBACK_ID,
    RAIL_PULL_REQUESTS_ID, RAIL_REPOSITORY_ID, RAIL_SETTINGS_ID, account_line_selector,
};
use crate::model::{ChromeAction, ShellEntry, ShellEntryKind, ShellPage};
use crate::molecules::{DropdownAlign, dropdown_host, icon_label, menu_row};
use crate::theme;

const RAIL_PADDING_PX: f32 = 8.0;

fn account_menu(
    open: bool,
    accounts: &[(ProviderKind, String)],
    on_chrome: &ActionHandler<ChromeAction>,
) -> Div {
    let trigger = control_chrome(
        pressable(
            div()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .child(avatar(copy::ANONYMOUS_INITIALS, theme::ACCOUNT_AVATAR_PX)),
            RAIL_ACCOUNT_ID,
            true,
            action_click(on_chrome, ChromeAction::ToggleAccountMenu),
        ),
        true,
    )
    .debug_selector(|| RAIL_ACCOUNT_ID.to_owned())
    .tooltip(text_tooltip(copy::ACCOUNT_MENU));
    let panel = open.then(|| {
        div()
            .flex()
            .flex_col()
            .p(px(theme::MENU_PADDING_PX))
            .children(accounts.iter().enumerate().map(|(index, (kind, login))| {
                div()
                    .debug_selector(move || account_line_selector(index))
                    .px_3()
                    .py_1()
                    .text_sm()
                    .text_color(rgb(theme::palette().text_secondary))
                    .child(icon_label(provider_icon(*kind), login.clone()))
            }))
            .child(div().debug_selector(|| ACCOUNT_MANAGE_ID.to_owned()).child(menu_row(
                ACCOUNT_MANAGE_ID,
                copy::ACCOUNT_MANAGE,
                true,
                false,
                action_click(on_chrome, ChromeAction::ManageAccounts),
            )))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_chrome);
    dropdown_host(
        trigger,
        panel,
        theme::ACCOUNT_MENU_WIDTH_PX,
        DropdownAlign::StartAbove,
        move |_, _, cx| dismiss(ChromeAction::DismissAccountMenu, cx),
    )
}

pub fn icon_rail(
    active: ShellPage,
    entries: &[ShellEntry],
    account_menu_open: bool,
    accounts: &[(ProviderKind, String)],
    on_select: &ActionHandler<ShellPage>,
    on_chrome: &ActionHandler<ChromeAction>,
) -> Div {
    let item = |page: ShellPage, id: &'static str, name: IconName, selected: bool| {
        rail_item(id, name, selected).cursor_pointer().on_click(action_click(on_select, page))
    };
    let rail = div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .w(px(theme::RAIL_WIDTH_PX))
        .p(px(RAIL_PADDING_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    let selected =
        |kind: ShellEntryKind| entries.iter().any(|entry| entry.kind == kind && entry.selected);
    let repository_open = entries.iter().any(|entry| entry.kind == ShellEntryKind::Repository);
    rail.child(item(
        ShellPage::Dashboard,
        RAIL_DASHBOARD_ID,
        IconName::House,
        selected(ShellEntryKind::Dashboard),
    ))
    .when(repository_open, |rail| {
        rail.child(item(
            ShellPage::Workspace,
            RAIL_REPOSITORY_ID,
            IconName::Folder,
            selected(ShellEntryKind::Repository),
        ))
    })
    .child(
        item(
            ShellPage::PullRequests,
            RAIL_PULL_REQUESTS_ID,
            IconName::GitPullRequest,
            active == ShellPage::PullRequests,
        )
        .tooltip(text_tooltip(copy::PR_RAIL_TOOLTIP)),
    )
    .child(item(ShellPage::Agents, RAIL_AGENTS_ID, IconName::Bot, active == ShellPage::Agents))
    .child(
        rail_item(RAIL_FEEDBACK_ID, IconName::MessageSquarePlus, false)
            .mt_auto()
            .cursor_pointer()
            .on_click(action_click(on_chrome, ChromeAction::OpenFeedback))
            .tooltip(text_tooltip(copy::FEEDBACK_RAIL_TOOLTIP)),
    )
    .child(item(
        ShellPage::Settings,
        RAIL_SETTINGS_ID,
        IconName::Settings,
        active == ShellPage::Settings,
    ))
    .child(account_menu(account_menu_open, accounts, on_chrome))
}
