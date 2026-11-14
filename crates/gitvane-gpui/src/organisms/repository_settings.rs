use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div};

use crate::atoms::{
    ActionHandler, SurfaceVariant, action_click, heading, muted_text, pressable, section_title,
    surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    DISCARD_CONFIRMATION, REPO_SETTINGS_CLOSE_ID, REPO_SETTINGS_NOTICE_SELECTOR,
    REPO_SETTINGS_PANEL_SELECTOR, repo_settings_action_id, repo_settings_row_id,
    repo_settings_tab_id,
};
use crate::model::{
    ManagementConfirmation, RepositorySettingsAction, RepositorySettingsBody,
    RepositorySettingsRow, RepositorySettingsTab,
};
use crate::molecules::{empty_state, settings_row_frame};
use crate::organisms::{
    discard_confirmation, settings_page, settings_shell, settings_tree_frame, settings_tree_row,
};

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

fn tree(active: RepositorySettingsTab, on_action: &RepositorySettingsHandler) -> Div {
    settings_tree_frame().children(RepositorySettingsTab::ALL.map(|tab| {
        let id = repo_settings_tab_id(tab.slug());
        let selector = id.to_string();
        pressable(
            settings_tree_row(tab.label(), active == tab, None).debug_selector(move || selector),
            id,
            true,
            action_click(on_action, RepositorySettingsAction::Select(tab)),
        )
    }))
}

fn row(index: usize, entry: &RepositorySettingsRow, on_action: &RepositorySettingsHandler) -> Div {
    settings_row_frame(
        repo_settings_row_id(index),
        [
            section_title(entry.label.clone()).into_any_element(),
            muted_text(entry.detail.clone()).into_any_element(),
        ],
        entry.actions.iter().map(|(action, label)| {
            let id = repo_settings_action_id(index, label);
            let selector = id.to_string();
            div()
                .debug_selector(move || selector)
                .child(text_action(id, *label, true, action_click(on_action, action.clone())))
                .into_any_element()
        }),
    )
}

fn section(
    tab: RepositorySettingsTab,
    body: &RepositorySettingsBody,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let content = match body {
        RepositorySettingsBody::Loading => div().child(empty_state(
            copy::REPO_SETTINGS_LOADING,
            None,
            REPO_SETTINGS_NOTICE_SELECTOR,
        )),
        RepositorySettingsBody::Notice(line) => {
            div().child(empty_state(line, None, REPO_SETTINGS_NOTICE_SELECTOR))
        }
        RepositorySettingsBody::Rows(rows) => div()
            .flex()
            .flex_col()
            .children(rows.iter().enumerate().map(|(index, entry)| row(index, entry, on_action))),
    };
    settings_card(tab.label()).child(content).children(sections)
}

pub fn settings_card(title: &'static str) -> Div {
    surface(SurfaceVariant::Standard).p_4().gap_2().child(heading(title))
}

pub fn settings_card_with_action(title: &'static str, action: Option<Stateful<Div>>) -> Div {
    let Some(action) = action else {
        return settings_card(title);
    };
    surface(SurfaceVariant::Standard)
        .p_4()
        .gap_2()
        .child(div().flex().items_center().justify_between().child(heading(title)).child(action))
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let page = div()
        .flex()
        .flex_col()
        .gap_3()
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
        .children(match body {
            Some(body) => Some(section(tab, body, sections, on_action)),
            None => sections,
        });
    settings_shell(
        copy::REPO_SETTINGS_TITLE,
        None::<Vec<AnyElement>>,
        text_action(
            REPO_SETTINGS_CLOSE_ID,
            copy::REPO_SETTINGS_CLOSE,
            true,
            action_click(on_action, RepositorySettingsAction::Close),
        ),
        tree(tab, on_action),
        settings_page(page),
        div(),
    )
    .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
}
