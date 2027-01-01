use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};
use texts::Caption;

use crate::atoms::{ClickHandler, meta_text, secondary_button, section_title};
use crate::copy;
use crate::element_ids::{
    REPOSITORY_RECOVERY_LOCATE_SELECTOR, REPOSITORY_RECOVERY_REMOVE_SELECTOR,
    REPOSITORY_RECOVERY_REOPEN_SELECTOR,
};
use crate::molecules::centred_notice_state;

pub struct RecoveryHandlers {
    pub reopen: ClickHandler,
    pub locate: ClickHandler,
    pub remove: ClickHandler,
}

pub struct RecoveryNotice {
    pub line: &'static str,
    pub detail: Option<SharedString>,
}

fn recovery_button(
    id: &'static str,
    label: impl Into<Caption>,
    handler: ClickHandler,
) -> Stateful<Div> {
    let label: Caption = label.into();
    secondary_button(id, label, move |event, window, cx| handler(event, window, cx))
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
        Some(notice) => centred_notice_state(notice.line, notice.detail, selector),
        None => div().debug_selector(move || selector.to_owned()),
    };
    layout::column(layout::NORMAL)
        .flex_1()
        .items_center()
        .justify_center()
        .p_4()
        .child(section_title(title))
        .children(location.map(meta_text))
        .child(state)
        .child(
            layout::row(layout::NORMAL)
                .child(recovery_button(
                    REPOSITORY_RECOVERY_REOPEN_SELECTOR,
                    copy::REOPEN,
                    handlers.reopen,
                ))
                .children(locatable.then(|| {
                    recovery_button(
                        REPOSITORY_RECOVERY_LOCATE_SELECTOR,
                        copy::COMMON_LOCATE_REPOSITORY,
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
