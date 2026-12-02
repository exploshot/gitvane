use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, back_action, badge, button, muted_text,
    press, press_if, pressable, section_title, text_action, toggle,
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
use crate::molecules::{
    SettingRowMeta, empty_state, setting_row_frame, settings_group, settings_groups,
    settings_row_frame,
};
use crate::organisms::{
    SettingsPageHeader, discard_confirmation, settings_nav_group, settings_page, settings_shell,
    settings_tree_frame, settings_tree_row, tracker_empty_line,
};
use crate::theme;

pub type RepositorySettingsHandler = ActionHandler<RepositorySettingsAction>;

fn tree(active: RepositorySettingsTab, on_action: &RepositorySettingsHandler) -> Div {
    settings_tree_frame().child(settings_nav_group(
        copy::REPO_SETTINGS_NAV_CAPTION,
        RepositorySettingsTab::ALL.map(|tab| {
            let id = repo_settings_tab_id(tab.slug());
            let selector = id.to_string();
            pressable(
                settings_tree_row(tab.label(), active == tab, None)
                    .debug_selector(move || selector),
                id,
                press(action_click(on_action, RepositorySettingsAction::Select(tab))),
            )
            .into_any_element()
        }),
    ))
}

fn row(index: usize, entry: &RepositorySettingsRow, on_action: &RepositorySettingsHandler) -> Div {
    let valued = entry.actions.is_empty() && entry.toggled.is_none();
    let control = if valued {
        muted_text(entry.detail.clone()).into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .gap_3()
            .children(entry.actions.iter().map(|(action, label)| {
                let id = repo_settings_action_id(index, label);
                let click = action_click(on_action, action.clone());
                match entry.toggled {
                    Some(on) => toggle(id, on, true, click).into_any_element(),
                    None => text_action(id, *label, press(click)).into_any_element(),
                }
            }))
            .into_any_element()
    };
    let help = if valued { String::new() } else { entry.detail.clone() };
    setting_row_frame(
        repo_settings_row_id(index),
        SettingRowMeta {
            label: entry.label.clone().into(),
            help: help.into(),
            tag: None,
            modified: false,
            stacked: false,
        },
        control,
        None,
    )
}

pub fn tracker_group(
    rows: &[RepositorySettingsRow],
    first_index: usize,
    on_action: &RepositorySettingsHandler,
) -> Vec<AnyElement> {
    if rows.is_empty() {
        return vec![tracker_empty_line().into_any_element()];
    }
    (first_index..)
        .zip(rows)
        .map(|(index, entry)| row(index, entry, on_action).into_any_element())
        .collect()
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
            repo_settings_action_id(index, copy::ACTION_REVOKE),
            copy::ACTION_REVOKE,
            press(action_click(
                on_action,
                RepositorySettingsAction::RevokeGrant(grant.identity.clone()),
            )),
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
    let authorize = button(
        ButtonKind::Primary,
        AUTHORIZE_GRANT_ID,
        label,
        press_if(!body.authorizing, action_click(on_action, RepositorySettingsAction::Authorize)),
    );
    let help = div().py_3().child(muted_text(copy::REPO_SETTINGS_ACCESS_HELP)).into_any_element();
    let grants: Vec<AnyElement> = match &body.grants {
        Some(grants) if grants.is_empty() => vec![
            empty_state(copy::REPO_SETTINGS_GRANTS_EMPTY, None, REPO_SETTINGS_NOTICE_SELECTOR)
                .into_any_element(),
        ],
        Some(grants) => grants
            .iter()
            .enumerate()
            .map(|(index, grant)| grant_row(index, grant, on_action).into_any_element())
            .collect(),
        None => Vec::new(),
    };
    settings_group(
        RepositorySettingsTab::Access.group_title(),
        Some(copy::REPO_SETTINGS_ACCESS_DESCRIPTION.into()),
        Some(authorize.into_any_element()),
        std::iter::once(help).chain(grants),
    )
}

fn section(
    tab: RepositorySettingsTab,
    body: &RepositorySettingsBody,
    on_action: &RepositorySettingsHandler,
) -> Div {
    match body {
        RepositorySettingsBody::Notice(line) => settings_group(
            tab.group_title(),
            None,
            None,
            [empty_state(line, None, REPO_SETTINGS_NOTICE_SELECTOR).into_any_element()],
        ),
        RepositorySettingsBody::Rows(rows) => settings_group(
            tab.group_title(),
            None,
            None,
            (0..).zip(rows).map(|(index, entry)| row(index, entry, on_action).into_any_element()),
        ),
        RepositorySettingsBody::Access(body) => access(body, on_action),
    }
}

pub fn repository_settings_panel(
    tab: RepositorySettingsTab,
    name: Option<SharedString>,
    body: Option<&RepositorySettingsBody>,
    confirmation: Option<ManagementConfirmation>,
    sections: Option<Div>,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let groups = settings_groups(
        confirmation
            .map(|text| {
                discard_confirmation(
                    DISCARD_CONFIRMATION,
                    text.title,
                    &text.subject,
                    text.warning,
                    text.confirm,
                    Box::new(action_click(on_action, RepositorySettingsAction::ConfirmRevoke)),
                    Box::new(action_click(on_action, RepositorySettingsAction::CancelRevoke)),
                )
                .into_any_element()
            })
            .into_iter()
            .chain(body.map(|body| section(tab, body, on_action).into_any_element()))
            .chain(sections.map(IntoElement::into_any_element)),
    );
    let header = SettingsPageHeader {
        breadcrumb: copy::breadcrumb(
            copy::REPO_SETTINGS_TITLE,
            copy::REPO_SETTINGS_NAV_CAPTION,
            tab.label(),
        )
        .into(),
        title: tab.label(),
        description: tab.description(),
    };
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
        settings_page(Some(header), groups),
        None::<Div>,
    )
    .debug_selector(|| REPO_SETTINGS_PANEL_SELECTOR.to_owned())
}
