use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{ButtonKind, IconName, IconSize, button, icon_sized, muted_text};
use crate::copy;
use crate::element_ids::{REVIEW_PREVIEW_CARD_SELECTOR, REVIEW_PREVIEW_INSTALL_ID};
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;
use gpui_base::v_flex;

fn missing_line() -> Div {
    div()
        .flex()
        .gap_1()
        .child(muted_text(copy::REVIEW_PREVIEW_CARD_MISSING_LABEL))
        .child(div().child(SharedString::from(copy::REVIEW_PREVIEW_CARD_MISSING)))
}

pub fn preview_runtime_hovercard(
    installing: bool,
    on_install: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    hovercard_frame(REVIEW_PREVIEW_CARD_SELECTOR)
        .child(
            hovercard_header()
                .flex()
                .items_center()
                .gap_1()
                .child(icon_sized(IconName::Eye, IconSize::Nav, palette.text_muted))
                .child(copy::REVIEW_PREVIEW_RUNTIME_MISSING),
        )
        .child(
            v_flex()
                .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
                .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
                .child(
                    div()
                        .text_color(rgb(palette.text_secondary))
                        .child(copy::REVIEW_PREVIEW_CARD_PURPOSE),
                )
                .child(missing_line())
                .child(button(
                    ButtonKind::Primary,
                    REVIEW_PREVIEW_INSTALL_ID,
                    if installing {
                        copy::REVIEW_PREVIEW_RUNTIME_INSTALLING
                    } else {
                        copy::REVIEW_PREVIEW_INSTALL
                    },
                    !installing,
                    on_install,
                )),
        )
}
