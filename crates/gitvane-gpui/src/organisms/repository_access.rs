use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div};

use crate::atoms::{
    BadgeTone, ButtonKind, TooltipExt, action_click, action_press_if, badge, button, info_hint,
    muted_text, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    AUTHORIZE_GRANT_ID, DISCARD_CONFIRMATION, REPO_SETTINGS_NOTICE_SELECTOR, info_hint_id,
    repo_settings_action_id, repo_settings_row_id,
};
use crate::model::{
    ManagementConfirmation, OpenFolder, RepositoryAccessBody, RepositoryGrantRow,
    RepositorySettingsAction, RepositorySettingsTab, RevokeRefusal,
};
use crate::molecules::{RowHeading, empty_state, explained_group, settings_row_frame};
use crate::organisms::{RepositorySettingsHandler, discard_confirmation};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessListing {
    ThisRepository,
    Everywhere,
}

fn grant_row(index: usize, grant: &RepositoryGrantRow, revoke: Option<AnyElement>) -> Div {
    let (status, tone) = if grant.active {
        (copy::REPO_SETTINGS_GRANT_ACTIVE, BadgeTone::Success)
    } else {
        (copy::REPO_SETTINGS_GRANT_NEEDS_AUTHORIZATION, BadgeTone::Warning)
    };
    let folder = copy::home_relative(&grant.path);
    let name = section_title(folder.clone()).font_family(theme::MONO_FONT_FAMILY);
    let heading = RowHeading {
        name: Some(name.into_any_element()),
        ..RowHeading::new(folder, &copy::ABOUT_REPOSITORY_ACCESS_FOLDER)
    };
    settings_row_frame(
        repo_settings_row_id(index),
        heading,
        [layout::inline(layout::NORMAL)
            .child(badge(status, tone))
            .child(muted_text(grant.granted.clone()))
            .into_any_element()],
        revoke,
    )
}

fn revoke_action(
    index: usize,
    grant: &RepositoryGrantRow,
    open: &[OpenFolder],
    on_action: &RepositorySettingsHandler,
) -> AnyElement {
    let held = open.iter().any(|folder| grant.holds(folder));
    let revoke = RepositorySettingsAction::RevokeGrant(grant.identity.clone());
    text_action(
        repo_settings_action_id(index, copy::ACTION_REVOKE),
        copy::ACTION_REVOKE,
        action_press_if(!held, on_action, revoke),
    )
    .when(held, |action| action.hint(RevokeRefusal::OpenRepository.line()))
    .into_any_element()
}

pub fn repository_access_group(
    body: &RepositoryAccessBody,
    listing: AccessListing,
    on_action: &RepositorySettingsHandler,
) -> Div {
    let label = if body.authorizing {
        copy::REPO_SETTINGS_AUTHORIZING
    } else {
        copy::REPO_SETTINGS_AUTHORIZE
    };
    let needed = listing == AccessListing::Everywhere
        || body.grants.as_ref().is_some_and(|grants| !grants.iter().any(|grant| grant.active));
    let authorize = needed.then(|| {
        button(
            ButtonKind::Primary,
            AUTHORIZE_GRANT_ID,
            label,
            action_press_if(!body.authorizing, on_action, RepositorySettingsAction::Authorize),
        )
        .into_any_element()
    });
    let (title, empty) = match listing {
        AccessListing::ThisRepository => {
            (RepositorySettingsTab::Access.group_title(), copy::REPO_SETTINGS_GRANT_MISSING)
        }
        AccessListing::Everywhere => {
            (copy::REPO_SETTINGS_GROUP_ACCESS_ALL, copy::REPO_SETTINGS_GRANTS_EMPTY)
        }
    };
    let here = listing == AccessListing::ThisRepository;
    let note = |shown: bool, text: &'static str| shown.then(|| muted_text(text).into_any_element());
    let held = body.grants.as_ref().is_some_and(|grants| !grants.is_empty());
    let elsewhere = note(here && body.elsewhere, copy::REPO_SETTINGS_GRANT_ELSEWHERE);
    let way = note(here && held, copy::REPO_SETTINGS_REVOKE_WHERE);
    let grants: Vec<AnyElement> = match &body.grants {
        Some(grants) if grants.is_empty() => {
            vec![empty_state(empty, None, REPO_SETTINGS_NOTICE_SELECTOR).into_any_element()]
        }
        Some(grants) => grants
            .iter()
            .enumerate()
            .map(|(index, grant)| {
                let revoke = (!here).then(|| revoke_action(index, grant, &body.open, on_action));
                grant_row(index, grant, revoke).into_any_element()
            })
            .collect(),
        None => Vec::new(),
    };
    let about = info_hint(info_hint_id(title), title, &copy::ABOUT_REPOSITORY_ACCESS);
    let rows = elsewhere.into_iter().chain(grants).chain(way);
    explained_group(title, Some(about.into_any_element()), None, authorize, rows)
}

pub fn access_confirmation(
    text: ManagementConfirmation,
    on_action: &RepositorySettingsHandler,
) -> Div {
    discard_confirmation(
        DISCARD_CONFIRMATION,
        text.title,
        &text.subject,
        text.warning,
        text.confirm,
        Box::new(action_click(on_action, RepositorySettingsAction::ConfirmRevoke)),
        Box::new(action_click(on_action, RepositorySettingsAction::CancelRevoke)),
    )
}
