use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Window, div, rgb};

use crate::atoms::{IconName, IconSize, icon_sized, muted_text, press_if};
use crate::copy;
use crate::element_ids::{REVIEW_PREVIEW_CARD_SELECTOR, REVIEW_PREVIEW_INSTALL_ID};
use crate::model::PreviewRuntimeState;
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;
use gpui_base::v_flex;

pub fn preview_runtime_hovercard(
    state: PreviewRuntimeState,
    on_install: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let palette = theme::palette();
    let unsupported = state == PreviewRuntimeState::UnavailableInBuild;
    let title = if unsupported {
        copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE
    } else {
        copy::REVIEW_PREVIEW_RUNTIME_MISSING
    };
    let body = v_flex().child(
        div().text_color(rgb(palette.text_secondary)).child(copy::REVIEW_PREVIEW_CARD_PURPOSE),
    );
    let action = (!unsupported).then(|| {
        let installing = state == PreviewRuntimeState::Installing;
        let label = if installing {
            copy::REVIEW_PREVIEW_RUNTIME_INSTALLING
        } else {
            copy::REVIEW_PREVIEW_INSTALL
        };
        (REVIEW_PREVIEW_INSTALL_ID, label, press_if(!installing, on_install))
    });
    let body = if unsupported {
        body.child(div().child(copy::REVIEW_PREVIEW_BUILD_UNAVAILABLE_DETAIL))
    } else {
        body.child(
            layout::row(layout::COMPACT)
                .child(muted_text(copy::REVIEW_PREVIEW_CARD_MISSING_LABEL))
                .child(div().child(copy::REVIEW_PREVIEW_CARD_MISSING)),
        )
    };
    hovercard_frame(
        REVIEW_PREVIEW_CARD_SELECTOR,
        hovercard_header()
            .flex()
            .items_center()
            .gap_1()
            .child(icon_sized(IconName::Eye, IconSize::Nav, palette.text_muted))
            .child(title),
        body,
        action,
        None,
    )
}
