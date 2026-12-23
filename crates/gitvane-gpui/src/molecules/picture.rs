use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{App, Global, Image, ObjectFit, RenderImage, Window, img};

use crate::lru::Lru;

const BYTES_PER_MIB: usize = 1024 * 1024;
pub const PICTURE_BYTE_BUDGET: usize = 192 * BYTES_PER_MIB;
pub const PICTURE_ACTIVE_WINDOW: Duration = Duration::from_secs(10);

struct Shown {
    touched: Instant,
    bytes: usize,
}

#[derive(Default)]
struct ShownPictures(Lru<Arc<Image>, Shown>);

impl Global for ShownPictures {}

pub fn rendered_bytes(rendered: &RenderImage) -> usize {
    (0..rendered.frame_count()).filter_map(|frame| rendered.as_bytes(frame)).map(<[u8]>::len).sum()
}

#[derive(IntoElement)]
pub struct Picture {
    pub image: Arc<Image>,
    pub raster_bytes: usize,
    pub fit: ObjectFit,
}

impl RenderOnce for Picture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rendered = self.image.clone().get_render_image(window, cx);
        let bytes = rendered.map_or(self.raster_bytes, |rendered| rendered_bytes(&rendered));
        let pictures = &mut cx.default_global::<ShownPictures>().0;
        pictures.insert(self.image.clone(), Shown { touched: Instant::now(), bytes });
        let evicted = pictures.trim_bytes(
            PICTURE_BYTE_BUDGET,
            |shown| shown.bytes,
            |shown| shown.touched.elapsed() < PICTURE_ACTIVE_WINDOW,
        );
        for image in evicted {
            if let Some(rendered) = image.clone().get_render_image(window, cx) {
                cx.drop_image(rendered, Some(window));
            }
            image.remove_asset(cx);
        }
        img(self.image).absolute().size_full().object_fit(self.fit)
    }
}
