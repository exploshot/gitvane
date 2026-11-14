use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ClickHandler, action_button, muted_text};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_RECOVERY_LOCATE_ID, REPOSITORY_RECOVERY_LOCATE_SELECTOR,
    REPOSITORY_RECOVERY_REMOVE_ID, REPOSITORY_RECOVERY_REMOVE_SELECTOR,
    REPOSITORY_RECOVERY_REOPEN_ID, REPOSITORY_RECOVERY_REOPEN_SELECTOR,
};
use crate::molecules::empty_state;

pub struct RecoveryHandlers {
    pub reopen: ClickHandler,
    pub locate: ClickHandler,
    pub remove: ClickHandler,
}

pub struct RecoveryNotice {
    pub line: &'static str,
    pub detail: Option<&'static str>,
}

fn recovery_button(
    id: &'static str,
    selector: &'static str,
    label: &'static str,
    handler: ClickHandler,
) -> Div {
    div().debug_selector(move || selector.to_owned()).child(action_button(
        id,
        label,
        true,
        move |event, window, cx| handler(event, window, cx),
    ))
}

pub fn repository_recovery(
    path: String,
    notice: Option<RecoveryNotice>,
    selector: &'static str,
    handlers: RecoveryHandlers,
) -> Div {
    let state = match notice {
        Some(notice) => empty_state(notice.line, notice.detail, selector),
        None => div().debug_selector(move || selector.to_owned()),
    };
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .child(muted_text(path))
        .child(state)
        .child(
            div()
                .flex()
                .gap_2()
                .child(recovery_button(
                    REPOSITORY_RECOVERY_REOPEN_ID,
                    REPOSITORY_RECOVERY_REOPEN_SELECTOR,
                    copy::REOPEN,
                    handlers.reopen,
                ))
                .child(recovery_button(
                    REPOSITORY_RECOVERY_LOCATE_ID,
                    REPOSITORY_RECOVERY_LOCATE_SELECTOR,
                    copy::REPOSITORY_LOCATE,
                    handlers.locate,
                ))
                .child(recovery_button(
                    REPOSITORY_RECOVERY_REMOVE_ID,
                    REPOSITORY_RECOVERY_REMOVE_SELECTOR,
                    copy::REMOVE_RECENT,
                    handlers.remove,
                )),
        )
}
