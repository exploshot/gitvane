use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, REPO_SETTINGS_BAR_SELECTOR, REPO_SETTINGS_CLOSE_ID,
    REPO_SETTINGS_LIST_ID, REPO_SETTINGS_NOTICE_SELECTOR, REPO_SETTINGS_OPEN_ID,
    REPO_SETTINGS_PANEL_SELECTOR, repo_settings_action_id, repo_settings_row_id,
    repo_settings_tab_id,
};
use crate::model::{
    ManagementConfirmation, RepositorySettingsAction, RepositorySettingsBody, RepositorySettingsTab,
};
use crate::molecules::{action_row, empty_state};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

pub fn repository_settings_toolbar(enabled: bool, on_action: &RepositorySettingsHandler) -> Div {
    div().child(action_button(
        REPO_SETTINGS_OPEN_ID,
        copy::REPO_SETTINGS_OPEN,
        enabled,
        action_click(on_action, RepositorySettingsAction::Select(RepositorySettingsTab::General)),
    ))
}

fn tab_bar(active: RepositorySettingsTab, on_action: &RepositorySettingsHandler) -> Div {
    div()
        .debug_selector(|| REPO_SETTINGS_BAR_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_1()
        .children(RepositorySettingsTab::ALL.map(|tab| {
            let label = if active == tab {
                copy::marked(copy::MARK_DONE, tab.label())
            } else {
                tab.label().to_owned()
            };
            div().debug_selector(|| repo_settings_tab_id(tab.slug()).to_string()).child(
                action_button(
                    repo_settings_tab_id(tab.slug()),
                    label,
                    true,
                    action_click(on_action, RepositorySettingsAction::Select(tab)),
                ),
            )
        }))
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let list = body.map(|body| match body {
        RepositorySettingsBody::Loading => div().child(empty_state(
            copy::REPO_SETTINGS_LOADING,
            None,
            REPO_SETTINGS_NOTICE_SELECTOR,
        )),
        RepositorySettingsBody::Notice(line) => {
            div().child(empty_state(line, None, REPO_SETTINGS_NOTICE_SELECTOR))
        }
        RepositorySettingsBody::Rows(rows) => div().child(
            div()
                .id(REPO_SETTINGS_LIST_ID)
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(theme::MANAGEMENT_LIST_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .children(rows.iter().enumerate().map(|(index, entry)| {
                    action_row(
                        repo_settings_row_id(index),
                        &entry.label,
                        &entry.detail,
                        &entry.actions,
                        |label| repo_settings_action_id(index, label),
                        on_action,
                    )
                })),
        ),
    });
    div()
        .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::REPO_SETTINGS_TITLE))
                .child(text_action(
                    REPO_SETTINGS_CLOSE_ID,
                    copy::REPO_SETTINGS_CLOSE,
                    true,
                    action_click(on_action, RepositorySettingsAction::Close),
                )),
        )
        .child(tab_bar(tab, on_action))
        .children(confirmation.map(|text| {
            discard_confirmation(
                DISCARD_CONFIRMATION,
                text.title,
                &text.subject,
                text.warning,
                text.confirm,
                Box::new(action_click(on_action, RepositorySettingsAction::ConfirmRevoke)),
                Box::new(action_click(on_action, RepositorySettingsAction::CancelRevoke)),
            )
        }))
        .children(list)
}
