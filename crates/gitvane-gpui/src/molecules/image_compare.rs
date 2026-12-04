use gpui::prelude::*;
use gpui::{App, Div, ElementId, ObjectFit, SharedString, Window, div, img, px, relative, rgb};

use crate::atoms::{SliderRange, meta_text, muted_text, slider_state, slider_value, value_slider};
use crate::copy;
use crate::element_ids::IMAGE_SWIPE_SELECTOR;
use crate::model::{DiffLayout, ImagePreview, ReadyImage, image_change_line};
use crate::theme;
use gpui_base::v_flex;

#[derive(IntoElement)]
pub struct ImageCompare {
    before: Option<ImagePreview>,
    after: Option<ImagePreview>,
    layout: DiffLayout,
    key: SharedString,
}

pub fn image_compare(
    before: Option<&ImagePreview>,
    after: Option<&ImagePreview>,
    layout: DiffLayout,
    key: impl Into<SharedString>,
) -> ImageCompare {
    ImageCompare { before: before.cloned(), after: after.cloned(), layout, key: key.into() }
}

fn info_line(preview: Option<&ImagePreview>) -> Option<Div> {
    preview.and_then(ImagePreview::info).map(meta_text)
}

fn face(preview: Option<&ImagePreview>) -> Div {
    match preview {
        Some(ImagePreview::Ready(ready)) => {
            div().relative().flex_1().min_h_0().overflow_hidden().child(picture(ready))
        }
        Some(ImagePreview::Notice(notice)) => muted_text(notice.line()),
        None => muted_text(copy::IMAGE_ABSENT),
    }
}

fn picture(ready: &ReadyImage) -> gpui::Img {
    img(ready.image.clone()).absolute().size_full().object_fit(ObjectFit::ScaleDown)
}

fn side(label: &'static str, preview: Option<&ImagePreview>) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_1()
        .child(muted_text(label))
        .child(face(preview))
        .children(info_line(preview))
}

fn both_ready<'a>(
    before: Option<&'a ImagePreview>,
    after: Option<&'a ImagePreview>,
) -> Option<(&'a ReadyImage, &'a ReadyImage)> {
    match (before, after) {
        (Some(ImagePreview::Ready(before)), Some(ImagePreview::Ready(after))) => {
            Some((before, after))
        }
        _ => None,
    }
}

fn reveal(after: &ReadyImage, percent: f32) -> Option<Div> {
    let hidden = percent / theme::IMAGE_SWIPE_MAX_PERCENT;
    (hidden < 1.0).then(|| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .left(relative(hidden))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(relative(1.0 / (1.0 - hidden)))
                    .child(picture(after)),
            )
    })
}

impl ImageCompare {
    fn swipe(
        &self,
        before: &ReadyImage,
        after: &ReadyImage,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let state = slider_state(
            ElementId::Name(self.key.clone()),
            SliderRange {
                min: theme::IMAGE_SWIPE_MIN_PERCENT,
                max: theme::IMAGE_SWIPE_MAX_PERCENT,
                step: theme::IMAGE_SWIPE_STEP_PERCENT,
            },
            theme::IMAGE_SWIPE_START_PERCENT,
            None,
            window,
            cx,
        );
        let percent = slider_value(&state, cx);
        v_flex()
            .gap_1()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(picture(before))
                    .children(reveal(after, percent)),
            )
            .child(div().debug_selector(|| IMAGE_SWIPE_SELECTOR.to_owned()).child(value_slider(
                &state,
                copy::IMAGE_SWIPE_LABEL,
                cx,
            )))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .children(info_line(self.before.as_ref()))
                    .children(info_line(self.after.as_ref())),
            )
    }
}

impl RenderOnce for ImageCompare {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let swipeable = self.layout == DiffLayout::Unified;
        let body = match both_ready(self.before.as_ref(), self.after.as_ref()) {
            Some((before, after)) if swipeable => self.swipe(before, after, window, cx),
            _ => div()
                .flex()
                .gap_3()
                .flex_1()
                .min_h_0()
                .child(side(copy::IMAGE_BEFORE, self.before.as_ref()))
                .child(side(copy::IMAGE_AFTER, self.after.as_ref())),
        };
        v_flex()
            .gap_1()
            .w_full()
            .h(px(theme::DIFF_IMAGE_BLOCK_ROWS as f32 * theme::DIFF_ROW_HEIGHT_PX))
            .overflow_hidden()
            .p(px(theme::DIFF_IMAGE_PADDING_PX))
            .bg(rgb(theme::palette().surface))
            .child(body)
            .children(image_change_line(self.before.as_ref(), self.after.as_ref()).map(meta_text))
    }
}
