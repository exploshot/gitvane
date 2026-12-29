use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, KeyDownEvent, ScrollHandle, SharedString,
    Stateful, Window, div,
};
use gpui_base::v_flex;

use super::{ModalSections, ModalShell, modal_bar, modal_footer, modal_shell};
use crate::atoms::{IconName, icon, section_title, steady_scrollbar_frame};
use crate::element_ids::{COMPANION_MODAL_BODY_ID, COMPANION_MODAL_SELECTOR, SCROLL_FRAME_SUFFIX};
use crate::molecules::content_layout as layout;
use crate::theme;

pub struct CompanionModalContent {
    pub symbol: Option<IconName>,
    pub title: SharedString,
    pub body: Vec<AnyElement>,
    pub footer: Option<Div>,
    pub width_px: f32,
    pub height_px: f32,
}

pub fn companion_modal(
    content: CompanionModalContent,
    close: Stateful<Div>,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    on_escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    modal_shell(
        &ModalShell {
            selector: COMPANION_MODAL_SELECTOR,
            width_px: content.width_px,
            height_px: content.height_px,
            focus,
        },
        ModalSections {
            header: modal_bar()
                .justify_between()
                .child(
                    layout::inline(layout::NORMAL)
                        .children(content.symbol.map(|name| icon(name, theme::palette().text)))
                        .child(section_title(content.title)),
                )
                .child(close),
            toolbar: div(),
            body: div().flex().flex_col().flex_1().min_h_0().child(steady_scrollbar_frame(
                (ElementId::from(COMPANION_MODAL_BODY_ID), SCROLL_FRAME_SUFFIX),
                scroll,
                div()
                    .id(COMPANION_MODAL_BODY_ID)
                    .pl_3()
                    .pr_5()
                    .pb_3()
                    .child(v_flex().children(content.body)),
            )),
            footer: content.footer.map_or_else(div, |footer| modal_footer().py_3().child(footer)),
        },
        on_escape,
    )
}
