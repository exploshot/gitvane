use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, BadgeTone, SurfaceVariant, action_button, action_click, back_action, badge,
    heading, muted_text, pressable, section_title, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    AUTHORIZE_GRANT_ID, DISCARD_CONFIRMATION, REPO_SETTINGS_CLOSE_ID,
    REPO_SETTINGS_NOTICE_SELECTOR, REPO_SETTINGS_PANEL_SELECTOR, repo_settings_action_id,
    repo_settings_row_id, repo_settings_tab_id,
};
use crate::model::{
    ManagementConfirmation, RepositoryAccessBody, RepositoryGrantRow, RepositorySettingsAction,
    RepositorySettingsBody, RepositorySettingsRow, RepositorySettingsTab,
};
use crate::molecules::{empty_state, settings_row_frame};
use crate::organisms::{
    discard_confirmation, settings_page, settings_shell, settings_tree_frame, settings_tree_row,
    tracker_empty_line,
};
use crate::theme;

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
            text_action(
                repo_settings_action_id(index, label),
                *label,
                true,
                action_click(on_action, action.clone()),
            )
            .into_any_element()
        }),
    )
}

fn rows_from<'a>(
    first_index: usize,
    rows: &'a [RepositorySettingsRow],
    on_action: &'a RepositorySettingsHandler,
) -> impl Iterator<Item = Div> + 'a {
    rows.iter().enumerate().map(move |(index, entry)| row(first_index + index, entry, on_action))
}

pub fn tracker_group(
    rows: &[RepositorySettingsRow],
    first_index: usize,
    on_action: &RepositorySettingsHandler,
) -> Vec<AnyElement> {
    if rows.is_empty() {
        return vec![tracker_empty_line().into_any_element()];
    }
    rows_from(first_index, rows, on_action).map(IntoElement::into_any_element).collect()
}

fn grant_row(
    index: usize,
    grant: &RepositoryGrantRow,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let (status, tone) = if grant.active {
        (copy::REPO_SETTINGS_GRANT_ACTIVE, BadgeTone::Success)
    } else {
        (copy::REPO_SETTINGS_GRANT_NEEDS_AUTHORIZATION, BadgeTone::Warning)
    };
    settings_row_frame(
        repo_settings_row_id(index),
        [
            section_title(grant.path.clone())
                .font_family(theme::MONO_FONT_FAMILY)
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(status, tone))
                .child(muted_text(grant.granted.clone()))
                .into_any_element(),
        ],
        [text_action(
            repo_settings_action_id(index, copy::REPO_SETTINGS_GRANT_REVOKE),
            copy::REPO_SETTINGS_GRANT_REVOKE,
            true,
            action_click(on_action, RepositorySettingsAction::RevokeGrant(grant.identity.clone())),
        )
        .into_any_element()],
    )
}

fn access(body: &RepositoryAccessBody, on_action: &RepositorySettingsHandler) -> Div {
    let label = if body.authorizing {
        copy::REPO_SETTINGS_AUTHORIZING
    } else {
        copy::REPO_SETTINGS_AUTHORIZE
    };
    let grants = match &body.grants {
        Some(grants) if grants.is_empty() => Some(div().child(empty_state(
            copy::REPO_SETTINGS_GRANTS_EMPTY,
            None,
            REPO_SETTINGS_NOTICE_SELECTOR,
        ))),
        Some(grants) => Some(div().flex().flex_col().children(
            grants.iter().enumerate().map(|(index, grant)| grant_row(index, grant, on_action)),
        )),
        None => None,
    };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(muted_text(copy::REPO_SETTINGS_ACCESS_DESCRIPTION))
        .child(muted_text(copy::REPO_SETTINGS_ACCESS_HELP))
        .child(div().flex().child(action_button(
            AUTHORIZE_GRANT_ID,
            label,
            !body.authorizing,
            action_click(on_action, RepositorySettingsAction::Authorize),
        )))
        .children(grants)
}

fn section(
    tab: RepositorySettingsTab,
    body: &RepositorySettingsBody,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let content = match body {
        RepositorySettingsBody::Notice(line) => {
            div().child(empty_state(line, None, REPO_SETTINGS_NOTICE_SELECTOR))
        }
        RepositorySettingsBody::Rows(rows) => {
            div().flex().flex_col().children(rows_from(0, rows, on_action))
        }
        RepositorySettingsBody::Access(body) => access(body, on_action),
    };
    settings_card(tab.label()).child(content).children(sections)
}

pub fn settings_card(title: &'static str) -> Div {
    settings_card_with_action(title, None)
}
pub fn settings_card_with_action(title: &'static str, action: Option<Stateful<Div>>) -> Div {
    surface(SurfaceVariant::Standard)
        .p_4()
        .gap_2()
        .child(div().flex().items_center().justify_between().child(heading(title)).children(action))
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    name: Option<SharedString>,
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
        name,
        None::<Vec<AnyElement>>,
        back_action(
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
