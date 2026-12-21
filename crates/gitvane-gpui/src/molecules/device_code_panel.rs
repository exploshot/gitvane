use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ClickHandler, muted_text, section_title, text_action};
use crate::copy;

pub struct DeviceCodeIds {
    pub code_selector: &'static str,
    pub open: &'static str,
    pub copy: &'static str,
    pub cancel: &'static str,
}

pub struct DeviceCodeActions {
    pub open: Option<ClickHandler>,
    pub copy: Option<ClickHandler>,
    pub cancel: Option<ClickHandler>,
}

pub fn device_code_panel(
    ids: &DeviceCodeIds,
    code: Option<&str>,
    expires_in_seconds: Option<u32>,
    actions: DeviceCodeActions,
) -> Div {
    let selector = ids.code_selector;
    let code = code.map(|code| {
        let code = code.to_owned();
        div()
            .debug_selector(|| selector.to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(muted_text(copy::ACCOUNT_SIGN_IN_CODE))
            .child(section_title(code))
            .child(muted_text(copy::ACCOUNT_SIGN_IN_CODE_HELP))
    });
    let expires = expires_in_seconds.map(|seconds| muted_text(copy::account_expires(seconds)));
    let copy_code = actions
        .copy
        .map(|on_click| text_action(ids.copy, copy::ACCOUNT_SIGN_IN_COPY_CODE, Some(on_click)));
    let open = actions.open.map(|on_click| {
        text_action(ids.open, copy::ACCOUNT_SIGN_IN_OPEN_VERIFICATION, Some(on_click))
    });
    let cancel = actions
        .cancel
        .map(|on_click| text_action(ids.cancel, copy::MODEL_ACTION_CANCEL, Some(on_click)));
    layout::column(layout::NORMAL)
        .children(code)
        .children(expires)
        .child(layout::row(layout::LOOSE).children(copy_code).children(open).children(cancel))
}
