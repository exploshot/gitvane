use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{ButtonKind, ClickHandler, button, meta_text, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_RECOVERY_LOCATE_SELECTOR, REPOSITORY_RECOVERY_REMOVE_SELECTOR,
    REPOSITORY_RECOVERY_REOPEN_SELECTOR,
};
use crate::molecules::empty_state;

pub struct RecoveryHandlers {
    pub reopen: ClickHandler,
    pub locate: ClickHandler,
    pub remove: ClickHandler,
}

pub struct RecoveryNotice {
    pub line: &'static str,
    pub detail: Option<SharedString>,
}

fn recovery_button(id: &'static str, label: &'static str, handler: ClickHandler) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, label, true, move |event, window, cx| {
        handler(event, window, cx)
    })
}

pub fn repository_recovery(
    title: String,
    location: Option<String>,
    locatable: bool,
    notice: Option<RecoveryNotice>,
    selector: &'static str,
    handlers: RecoveryHandlers,
) -> Div {
    let state = match notice {
        Some(notice) => empty_state(notice.line, None, selector)
            .items_center()
            .text_center()
            .children(notice.detail.map(muted_text)),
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
        .child(section_title(title))
        .children(location.map(meta_text))
        .child(state)
        .child(
            div()
                .flex()
                .gap_2()
                .child(recovery_button(
                    REPOSITORY_RECOVERY_REOPEN_SELECTOR,
                    copy::REOPEN,
                    handlers.reopen,
                ))
                .children(locatable.then(|| {
                    recovery_button(
                        REPOSITORY_RECOVERY_LOCATE_SELECTOR,
                        copy::REPOSITORY_LOCATE,
                        handlers.locate,
                    )
                }))
                .child(recovery_button(
                    REPOSITORY_RECOVERY_REMOVE_SELECTOR,
                    copy::REMOVE_RECENT,
                    handlers.remove,
                )),
        )
}
