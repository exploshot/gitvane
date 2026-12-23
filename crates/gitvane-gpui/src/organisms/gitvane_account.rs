use gitvane_core::gitvane_account::INVITE_ONLY;
use gpui::prelude::*;
use gpui::{AnyElement, div};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEndpointStatus,
};

use crate::atoms::{
    ActionHandler, action_click, muted_text, press, press_if, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_GITVANE_CANCEL_ID, ACCOUNT_GITVANE_CODE_SELECTOR, ACCOUNT_GITVANE_CONNECT_ID,
    ACCOUNT_GITVANE_COPY_ID, ACCOUNT_GITVANE_DISCONNECT_ID, ACCOUNT_GITVANE_OPEN_ID,
    ACCOUNT_GITVANE_ROW_SELECTOR,
};
use crate::model::AccountAction;
use crate::molecules::{DeviceCodeActions, DeviceCodeIds, device_code_panel, settings_row_frame};
use gpui_base::v_flex;

const GITVANE_CODE_IDS: DeviceCodeIds = DeviceCodeIds {
    code_selector: ACCOUNT_GITVANE_CODE_SELECTOR,
    open: ACCOUNT_GITVANE_OPEN_ID,
    copy: ACCOUNT_GITVANE_COPY_ID,
    cancel: ACCOUNT_GITVANE_CANCEL_ID,
};

pub fn gitvane_account_row(
    status: &GitVaneAccountStatus,
    busy: bool,
    calling: bool,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let control = match status.state {
        GitVaneConnectionState::Connected | GitVaneConnectionState::Revoked => Some(text_action(
            ACCOUNT_GITVANE_DISCONNECT_ID,
            copy::ACCOUNT_GITVANE_DISCONNECT,
            press_if(!busy, action_click(on_action, AccountAction::DisconnectGitVane)),
        )),
        GitVaneConnectionState::Disconnected => Some(text_action(
            ACCOUNT_GITVANE_CONNECT_ID,
            copy::ACCOUNT_GITVANE_CONNECT,
            press_if(!busy, action_click(on_action, AccountAction::ConnectGitVane)),
        )),
        _ => None,
    };
    let mut details = vec![
        section_title(copy::ACCOUNT_GITVANE_TITLE).into_any_element(),
        muted_text(copy::gitvane_state_line(status.state)).into_any_element(),
    ];
    if let Some(GitVaneEndpointStatus::Unbound { code }) = &status.endpoint {
        details.push(
            muted_text(format!("{} ({code})", copy::ACCOUNT_GITVANE_ENDPOINT_PENDING))
                .into_any_element(),
        );
    }
    let row = settings_row_frame(
        ACCOUNT_GITVANE_ROW_SELECTOR.to_owned(),
        details,
        control.map(IntoElement::into_any_element),
    );
    let panel = status.enrollment.as_ref().map(|enrollment| {
        device_code_panel(
            &GITVANE_CODE_IDS,
            Some(enrollment.user_code.as_str()),
            Some(enrollment.expires_in_seconds),
            DeviceCodeActions {
                open: press(action_click(on_action, AccountAction::OpenGitVaneVerification)),
                copy: press(action_click(on_action, AccountAction::CopyGitVaneCode)),
                cancel: press_if(!calling, action_click(on_action, AccountAction::CancelGitVane)),
            },
        )
    });
    let panel = panel.map(|panel| div().pb_3().child(panel).child(muted_text(INVITE_ONLY)));
    v_flex().child(row).children(panel).into_any_element()
}
