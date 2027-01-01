use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, ElementId, ObjectFit, SharedString, Window, div, px, relative, rgb};

use crate::atoms::{
    SliderRange, meta_text, muted_text, skeleton_block, slider_state, slider_value, value_slider,
};
use crate::copy;
use crate::element_ids::lfs_download_id;
use crate::model::{DiffLayout, ImageNotice, ImagePreview, ReadyImage, image_change_line};
use crate::molecules::{LfsDownloadState, Picture, lfs_download_row};
use crate::organisms::FullSizeView;
use crate::theme;
use gpui_base::v_flex;

macro_rules! comparison {
    ($view:ident, $build:ident, $preview:ty $(, $extra:ident: $extra_type:ty)*) => {
        #[derive(Clone, IntoElement)]
        pub struct $view {
            before: Option<$preview>,
            after: Option<$preview>,
            before_lfs: Option<LfsDownloadState>,
            after_lfs: Option<LfsDownloadState>,
            layout: DiffLayout,
            key: SharedString,
            $($extra: $extra_type,)*
        }

        pub fn $build(
            before: Option<&$preview>,
            after: Option<&$preview>,
            before_lfs: Option<LfsDownloadState>,
            after_lfs: Option<LfsDownloadState>,
            layout: DiffLayout,
            key: impl Into<SharedString>,
            $($extra: $extra_type,)*
        ) -> $view {
            $view {
                before: before.cloned(),
                after: after.cloned(),
                before_lfs,
                after_lfs,
                layout,
                key: key.into(),
                $($extra,)*
            }
        }
    };
}

pub(super) use comparison;

comparison!(ImageCompare, image_compare, ImagePreview);

pub fn image_sheet(preview: &ImagePreview) -> Div {
    let inline = v_flex()
        .flex_1()
        .min_h_0()
        .p(px(theme::SPACE_8_PX))
        .child(face(Some(preview), None, lfs_download_id("sheet")))
        .children(info_line(Some(preview)));
    let ImagePreview::Ready(image) = preview else { return inline };
    let images = vec![Some(image.clone())];
    let size = image_extent(&images);
    v_flex().flex_1().min_h_0().child(FullSizeView {
        id: ElementId::NamedInteger("image-sheet".into(), image.image.id()),
        inline: inline.into_any_element(),
        size,
        title: copy::FULL_SIZE_IMAGE.into(),
        source: None,
        content: Rc::new(move |scale| image_canvas(&images, scale).into_any_element()),
        opens_on_click: true,
        open_on_mount: false,
        inset_px: theme::DIAGRAM_EXPAND_ICON_INSET_PX,
        on_close: None,
    })
}

fn image_extent(images: &[Option<ReadyImage>]) -> (f32, f32) {
    let extent = images.iter().flatten().fold((0.0_f32, 0.0_f32), |(width, height), image| {
        (width.max(image.dimensions.width as f32), height.max(image.dimensions.height as f32))
    });
    (extent.0 * images.len() as f32, extent.1)
}

fn image_canvas(images: &[Option<ReadyImage>], scale: f32) -> Div {
    let extent = image_extent(images);
    gpui_base::h_flex().items_start().children(images.iter().map(|image| {
        div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w(px(extent.0 / images.len() as f32 * scale))
            .h(px(extent.1 * scale))
            .children(image.as_ref().map(|image| {
                div()
                    .relative()
                    .flex_none()
                    .w(px(image.dimensions.width as f32 * scale))
                    .h(px(image.dimensions.height as f32 * scale))
                    .child(Picture { fit: ObjectFit::Contain, ..picture(image) })
            }))
    }))
}

fn info_line(preview: Option<&ImagePreview>) -> Option<Div> {
    preview.and_then(ImagePreview::info).map(meta_text)
}

fn clipped_box() -> Div {
    div().relative().flex_1().min_h_0().overflow_hidden()
}

fn overlay_box() -> Div {
    div().absolute().top_0().bottom_0().right_0()
}

fn face(
    preview: Option<&ImagePreview>,
    lfs: Option<&LfsDownloadState>,
    lfs_id: SharedString,
) -> Div {
    match preview {
        Some(ImagePreview::Ready(ready)) => clipped_box().child(picture(ready)),
        Some(ImagePreview::Notice(ImageNotice::Loading)) => {
            skeleton_block(&theme::PR_SKELETON_ROW_WIDTHS)
        }
        Some(ImagePreview::Notice(notice)) => v_flex()
            .gap_1()
            .child(muted_text(notice.line()))
            .children(lfs.cloned().map(|state| lfs_download_row(lfs_id, state))),
        None => muted_text(copy::IMAGE_ABSENT),
    }
}

fn picture(ready: &ReadyImage) -> Picture {
    Picture {
        image: ready.image.clone(),
        raster_bytes: ready.raster_bytes(),
        fit: ObjectFit::ScaleDown,
    }
}

fn side(
    label: &'static str,
    preview: Option<&ImagePreview>,
    lfs: Option<&LfsDownloadState>,
    lfs_id: SharedString,
) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .gap_1()
        .child(muted_text(label))
        .child(face(preview, lfs, lfs_id))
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
        overlay_box()
            .left(relative(hidden))
            .overflow_hidden()
            .child(overlay_box().w(relative(1.0 / (1.0 - hidden))).child(picture(after)))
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
        layout::column(layout::COMPACT)
            .flex_1()
            .min_h_0()
            .child(clipped_box().child(picture(before)).children(reveal(after, percent)))
            .child(div().child(value_slider(&state, copy::IMAGE_SWIPE_LABEL, cx)))
            .child(
                layout::row(layout::LOOSE)
                    .children(info_line(self.before.as_ref()))
                    .children(info_line(self.after.as_ref())),
            )
    }
}

impl RenderOnce for ImageCompare {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let swipeable = self.layout == DiffLayout::Unified;
        let body = match both_ready(self.before.as_ref(), self.after.as_ref()) {
            Some((before, after)) if swipeable && before.view == after.view => {
                self.swipe(before, after, window, cx)
            }
            _ => layout::row(layout::LOOSE)
                .flex_1()
                .min_h_0()
                .child(side(
                    copy::IMAGE_BEFORE.as_str(),
                    self.before.as_ref(),
                    self.before_lfs.as_ref(),
                    lfs_download_id(&format!("{}-before", self.key)),
                ))
                .child(side(
                    copy::IMAGE_AFTER.as_str(),
                    self.after.as_ref(),
                    self.after_lfs.as_ref(),
                    lfs_download_id(&format!("{}-after", self.key)),
                )),
        };
        let block = layout::column(layout::COMPACT)
            .w_full()
            .h(px(theme::DIFF_IMAGE_BLOCK_ROWS as f32 * theme::sized(theme::ROW_H_DENSE_PX)))
            .overflow_hidden()
            .p(px(theme::SPACE_8_PX))
            .bg(rgb(theme::palette().surface))
            .child(body)
            .children(image_change_line(self.before.as_ref(), self.after.as_ref()).map(meta_text));
        let shown = [&self.before, &self.after]
            .into_iter()
            .any(|side| matches!(side, Some(ImagePreview::Ready(_))));
        if !shown {
            return block.into_any_element();
        }
        let key: SharedString = format!("{}-full", self.key).into();
        let images: Vec<Option<ReadyImage>> = [self.before, self.after]
            .into_iter()
            .flatten()
            .map(|preview| match preview {
                ImagePreview::Ready(image) => Some(image),
                ImagePreview::Notice(_) => None,
            })
            .collect();
        let size = image_extent(&images);
        FullSizeView {
            id: ElementId::Name(key),
            inline: block.into_any_element(),
            content: Rc::new(move |scale| image_canvas(&images, scale).into_any_element()),
            size,
            title: copy::FULL_SIZE_IMAGE.into(),
            source: None,
            opens_on_click: false,
            open_on_mount: false,
            inset_px: 0.0,
            on_close: None,
        }
        .into_any_element()
    }
}
