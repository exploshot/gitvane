use gpui::prelude::*;
use gpui::{Div, div, img, px, rgb};

use crate::atoms::muted_text;
use crate::copy;
use crate::model::ImagePreview;
use crate::theme;

fn side(label: &'static str, preview: Option<&ImagePreview>) -> Div {
    let body = match preview {
        Some(ImagePreview::Ready(image)) => {
            div().flex_1().min_h_0().child(img(image.clone()).size_full()).into_any_element()
        }
        Some(ImagePreview::Notice(notice)) => muted_text(notice.line()).into_any_element(),
        None => muted_text(copy::IMAGE_ABSENT).into_any_element(),
    };
    div().flex().flex_col().flex_1().min_w_0().gap_1().child(muted_text(label)).child(body)
}

pub fn image_compare(before: Option<&ImagePreview>, after: Option<&ImagePreview>) -> Div {
    div()
        .flex()
        .gap_3()
        .w_full()
        .h(px(theme::DIFF_IMAGE_BLOCK_ROWS as f32 * theme::COMMIT_ROW_HEIGHT_PX))
        .p(px(theme::DIFF_IMAGE_PADDING_PX))
        .bg(rgb(theme::palette().surface))
        .child(side(copy::IMAGE_BEFORE, before))
        .child(side(copy::IMAGE_AFTER, after))
}
