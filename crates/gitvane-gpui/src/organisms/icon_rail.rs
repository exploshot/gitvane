use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, Role, div, px, rgb};
use shared_types::provider::ProviderKind;

use crate::atoms::{
    ActionHandler, IconName, TooltipExt, action_click, avatar, control_chrome, counted_rail_item,
    named, press, pressable, provider_icon, rail_item, tab_reachable,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_MANAGE_ID, RAIL_ACCOUNT_ID, RAIL_AGENTS_ID, RAIL_DASHBOARD_ID, RAIL_FEEDBACK_ID,
    RAIL_PULL_REQUESTS_ID, RAIL_REPOSITORY_ID, RAIL_SETTINGS_ID, account_line_selector,
};
use crate::model::{ChromeAction, ShellPage};
use crate::molecules::{DropdownAlign, dropdown_host, icon_label, menu_row, open_on_arrows};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

fn account_menu(
    open: bool,
    accounts: &[(ProviderKind, String)],
    on_chrome: &ActionHandler<ChromeAction>,
) -> Div {
    let avatar = avatar(symbols::ANONYMOUS_INITIALS, theme::ACCOUNT_AVATAR_PX);
    let trigger = control_chrome(
        named(
            pressable(
                h_flex().justify_center().rounded_full().child(avatar),
                RAIL_ACCOUNT_ID,
                press(action_click(on_chrome, ChromeAction::ToggleAccountMenu)),
            ),
            Role::Button,
            copy::ACCOUNT_MENU,
        ),
        true,
    )
    .debug_selector(|| RAIL_ACCOUNT_ID.to_owned())
    .hint(copy::ACCOUNT_MENU.as_str());
    let opener = action_click(on_chrome, ChromeAction::ToggleAccountMenu);
    let trigger = open_on_arrows(trigger, open, opener);
    let panel = open.then(|| {
        v_flex()
            .p(px(theme::MENU_PADDING_PX))
            .children(accounts.iter().enumerate().map(|(index, (kind, login))| {
                div()
                    .debug_selector(move || account_line_selector(index))
                    .px_3()
                    .py_1()
                    .type_primary()
                    .text_color(rgb(theme::palette().text_secondary))
                    .child(icon_label(provider_icon(*kind), login.clone()))
            }))
            .child(div().debug_selector(|| ACCOUNT_MANAGE_ID.to_owned()).child(menu_row(
                ACCOUNT_MANAGE_ID,
                copy::ACCOUNT_MANAGE.as_str(),
                false,
                press(action_click(on_chrome, ChromeAction::ManageAccounts)),
            )))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_chrome);
    dropdown_host(
        RAIL_ACCOUNT_ID,
        trigger,
        panel,
        theme::ACCOUNT_MENU_WIDTH_PX,
        DropdownAlign::StartAbove,
        move |_, _, cx| dismiss(ChromeAction::DismissAccountMenu, cx),
    )
}

pub fn icon_rail(
    active: ShellPage,
    repository_open: bool,
    account_menu_open: bool,
    accounts: &[(ProviderKind, String)],
    agents_needing: usize,
    on_select: &ActionHandler<ShellPage>,
    on_chrome: &ActionHandler<ChromeAction>,
) -> Div {
    let item = |page: ShellPage, id: &'static str, name: IconName, selected: bool, label| {
        rail_item(id, name, selected, label)
            .debug_selector(|| id.to_owned())
            .cursor_pointer()
            .on_click(action_click(on_select, page))
    };
    let rail = v_flex()
        .items_center()
        .gap_2()
        .w(px(theme::PANE_RAIL_PX))
        .p(px(theme::SPACE_8_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    rail.child(
        tab_reachable(item(
            ShellPage::Dashboard,
            RAIL_DASHBOARD_ID,
            IconName::House,
            active == ShellPage::Dashboard || (active == ShellPage::Workspace && !repository_open),
            copy::TAB_DASHBOARD,
        ))
        .hint(copy::TAB_DASHBOARD),
    )
    .when(repository_open, |rail| {
        rail.child(item(
            ShellPage::Workspace,
            RAIL_REPOSITORY_ID,
            IconName::Folder,
            active == ShellPage::Workspace,
            copy::COMMON_REPOSITORY,
        ))
    })
    .child(
        item(
            ShellPage::PullRequests,
            RAIL_PULL_REQUESTS_ID,
            IconName::GitPullRequest,
            active == ShellPage::PullRequests,
            copy::COMMON_PULL_REQUESTS,
        )
        .hint(copy::COMMON_PULL_REQUESTS),
    )
    .child(counted_rail_item(
        item(
            ShellPage::Agents,
            RAIL_AGENTS_ID,
            IconName::Bot,
            active == ShellPage::Agents,
            copy::COMMON_AGENTS,
        ),
        agents_needing,
    ))
    .child(
        rail_item(RAIL_FEEDBACK_ID, IconName::MessageSquarePlus, false, copy::COMMON_SEND_FEEDBACK)
            .mt_auto()
            .cursor_pointer()
            .debug_selector(|| RAIL_FEEDBACK_ID.to_owned())
            .on_click(action_click(on_chrome, ChromeAction::OpenFeedback))
            .hint(copy::COMMON_SEND_FEEDBACK.as_str()),
    )
    .child(item(
        ShellPage::Settings,
        RAIL_SETTINGS_ID,
        IconName::Settings,
        active == ShellPage::Settings,
        copy::COMMON_SETTINGS,
    ))
    .child(account_menu(account_menu_open, accounts, on_chrome))
}
