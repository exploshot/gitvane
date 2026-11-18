use gpui::prelude::*;
use gpui::{Div, div, img, px, rgb};

use crate::atoms::{meta_text, muted_text};
use crate::copy;
use crate::model::{ImagePreview, image_change_line};
use crate::theme;

fn side(label: &'static str, preview: Option<&ImagePreview>) -> Div {
    let body = match preview {
        Some(ImagePreview::Ready(ready)) => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(div().flex_1().min_h_0().child(img(ready.image.clone()).size_full()))
            .child(meta_text(ready.details()))
            .into_any_element(),
        Some(ImagePreview::Notice(notice)) => muted_text(notice.line()).into_any_element(),
        None => muted_text(copy::IMAGE_ABSENT).into_any_element(),
    };
    div().flex().flex_col().flex_1().min_w_0().gap_1().child(muted_text(label)).child(body)
}

pub fn image_compare(before: Option<&ImagePreview>, after: Option<&ImagePreview>) -> Div {
    let sides = div()
        .flex()
        .gap_3()
        .flex_1()
        .min_h_0()
        .child(side(copy::IMAGE_BEFORE, before))
        .child(side(copy::IMAGE_AFTER, after));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .h(px(theme::DIFF_IMAGE_BLOCK_ROWS as f32 * theme::DIFF_ROW_HEIGHT_PX))
        .p(px(theme::DIFF_IMAGE_PADDING_PX))
        .bg(rgb(theme::palette().surface))
        .child(sides)
        .children(image_change_line(before, after).map(meta_text))
}
