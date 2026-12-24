use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, KeyDownEvent, SharedString, Stateful, Window, div};

use super::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::atoms::{scroll_column, section_title};
use crate::element_ids::{COMPANION_MODAL_BODY_ID, COMPANION_MODAL_SELECTOR};
use crate::theme;

pub struct CompanionModalContent {
    pub title: SharedString,
    pub body: Vec<AnyElement>,
    pub footer: Option<Stateful<Div>>,
    pub height_px: f32,
}

pub fn companion_modal(
    content: CompanionModalContent,
    close: Stateful<Div>,
    focus: &FocusHandle,
    on_escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    modal_shell(
        &ModalShell {
            selector: COMPANION_MODAL_SELECTOR,
            width_px: theme::COMPANION_MODAL_WIDTH_PX,
            height_px: content.height_px,
            focus,
        },
        ModalSections {
            header: modal_bar().justify_between().child(section_title(content.title)).child(close),
            toolbar: div(),
            body: div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(scroll_column(COMPANION_MODAL_BODY_ID).px_3().pb_3().children(content.body)),
            footer: content.footer.map_or_else(div, |action| modal_footer().child(action)),
        },
        on_escape,
    )
}
