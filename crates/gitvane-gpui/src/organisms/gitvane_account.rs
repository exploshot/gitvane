use std::rc::Rc;

use gitvane_core::gitvane_account::INVITE_ONLY;
use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, KeyDownEvent, div};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEndpointStatus, GitVaneEnrollment,
};

use super::modal_overlay::{ModalSections, ModalShell, modal_shell};
use crate::atoms::{
    ActionHandler, ScrollRegion, action_press, action_press_if, muted_text, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    ACCOUNT_GITVANE_CANCEL_ID, ACCOUNT_GITVANE_CODE_SELECTOR, ACCOUNT_GITVANE_CONNECT_ID,
    ACCOUNT_GITVANE_COPY_ID, ACCOUNT_GITVANE_DISCONNECT_ID, ACCOUNT_GITVANE_MODAL_BODY_ID,
    ACCOUNT_GITVANE_MODAL_SELECTOR, ACCOUNT_GITVANE_OPEN_ID, ACCOUNT_GITVANE_ROW_SELECTOR,
};
use crate::model::AccountAction;
use crate::molecules::{
    DeviceCodeActions, DeviceCodeIds, device_code_panel, explained_heading, settings_row_frame,
};
use crate::theme;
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
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let control = match status.state {
        GitVaneConnectionState::Connected | GitVaneConnectionState::Revoked => Some(text_action(
            ACCOUNT_GITVANE_DISCONNECT_ID,
            copy::ACCOUNT_GITVANE_DISCONNECT,
            action_press_if(!busy, on_action, AccountAction::DisconnectGitVane),
        )),
        GitVaneConnectionState::Disconnected => Some(text_action(
            ACCOUNT_GITVANE_CONNECT_ID,
            copy::ACCOUNT_GITVANE_CONNECT,
            action_press_if(!busy, on_action, AccountAction::ConnectGitVane),
        )),
        _ => None,
    };
    let mut details = vec![
        explained_heading(
            ACCOUNT_GITVANE_ROW_SELECTOR,
            copy::ACCOUNT_GITVANE_TITLE,
            &copy::ABOUT_GITVANE_ACCOUNT,
        )
        .into_any_element(),
        muted_text(copy::gitvane_state_line(status.state)).into_any_element(),
    ];
    if let Some(GitVaneEndpointStatus::Unbound { code }) = &status.endpoint {
        details.push(
            muted_text(format!("{} ({code})", copy::ACCOUNT_GITVANE_ENDPOINT_PENDING))
                .into_any_element(),
        );
    }
    settings_row_frame(
        ACCOUNT_GITVANE_ROW_SELECTOR.to_owned(),
        details,
        control.map(IntoElement::into_any_element),
    )
    .into_any_element()
}

pub struct GitVaneSignInModal<'a> {
    pub enrollment: &'a GitVaneEnrollment,
    pub calling: bool,
    pub focus: &'a FocusHandle,
}

pub fn gitvane_sign_in_modal(
    props: &GitVaneSignInModal<'_>,
    on_action: &ActionHandler<AccountAction>,
) -> AnyElement {
    let content = v_flex()
        .my_auto()
        .flex_none()
        .gap_3()
        .px_3()
        .child(muted_text(copy::ACCOUNT_GITVANE_PENDING))
        .child(device_code_panel(
            &GITVANE_CODE_IDS,
            Some(props.enrollment.user_code.as_str()),
            Some(props.enrollment.expires_in_seconds),
            DeviceCodeActions {
                open: action_press(on_action, AccountAction::OpenGitVaneVerification),
                copy: action_press(on_action, AccountAction::CopyGitVaneCode),
                cancel: action_press_if(!props.calling, on_action, AccountAction::CancelGitVane),
            },
        ))
        .child(muted_text(INVITE_ONLY));
    let body = v_flex()
        .flex_1()
        .min_h_0()
        .child(v_flex().flex_1().min_h_0().child(content).scroll_y(ACCOUNT_GITVANE_MODAL_BODY_ID));
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell {
            selector: ACCOUNT_GITVANE_MODAL_SELECTOR,
            width_px: theme::GITVANE_SIGNIN_MODAL_WIDTH_PX,
            height_px: theme::GITVANE_SIGNIN_MODAL_HEIGHT_PX,
            focus: props.focus,
        },
        ModalSections {
            header: div().p_3().child(section_title(copy::ACCOUNT_GITVANE_TITLE)),
            toolbar: div(),
            body,
            footer: div(),
        },
        move |_: &KeyDownEvent, _, cx| escape(AccountAction::CancelGitVane, cx),
    )
}
