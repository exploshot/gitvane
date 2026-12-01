use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{ButtonKind, IconName, IconSize, button, icon_sized, muted_text};
use crate::copy;
use crate::element_ids::{REVIEW_PREVIEW_CARD_SELECTOR, REVIEW_PREVIEW_INSTALL_ID};
use crate::model::PreviewRuntimeState;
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

fn install_button(
    installing: bool,
    on_install: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = if installing {
        copy::REVIEW_PREVIEW_RUNTIME_INSTALLING
    } else {
        copy::REVIEW_PREVIEW_INSTALL
    };
    button(ButtonKind::Primary, REVIEW_PREVIEW_INSTALL_ID, label, !installing, on_install)
}

pub fn preview_runtime_hovercard(
    state: PreviewRuntimeState,
    on_install: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let unsupported = state == PreviewRuntimeState::UnavailableInBuild;
    let title = if unsupported {
        copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE
    } else {
        copy::REVIEW_PREVIEW_RUNTIME_MISSING
    };
    let body = v_flex()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
        .child(
            div().text_color(rgb(palette.text_secondary)).child(copy::REVIEW_PREVIEW_CARD_PURPOSE),
        );
    let body = if unsupported {
        body.child(div().child(copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE_DETAIL))
    } else {
        body.child(missing_line())
            .child(install_button(state == PreviewRuntimeState::Installing, on_install))
    };
    hovercard_frame(REVIEW_PREVIEW_CARD_SELECTOR)
        .child(
            hovercard_header()
                .flex()
                .items_center()
                .gap_1()
                .child(icon_sized(IconName::Eye, IconSize::Nav, palette.text_muted))
                .child(title),
        )
        .child(body)
}
