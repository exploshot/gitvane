use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Bounds, Canvas, canvas, fill, point, px, rgb, size};

use crate::theme;

const QUIET_MODULES: usize = 4;

pub fn qr_code(code: Arc<Vec<Vec<bool>>>) -> Canvas<()> {
    let modules = (code.len() + 2 * QUIET_MODULES) as f32;
    let module = (theme::QR_SIDE_PX / modules).floor();
    let margin = ((theme::QR_SIDE_PX - modules * module) / 2.0).floor();
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            window.paint_quad(fill(area, rgb(theme::QR_LIGHT)));
            for (line, modules) in code.iter().enumerate() {
                let top = area.origin.y + px(margin + (line + QUIET_MODULES) as f32 * module);
                let mut column = QUIET_MODULES;
                for run in modules.chunk_by(|left, right| left == right) {
                    let left = area.origin.x + px(margin + column as f32 * module);
                    column += run.len();
                    if run.first() == Some(&true) {
                        let extent = size(px(run.len() as f32 * module), px(module));
                        let bounds = Bounds::new(point(left, top), extent);
                        window.paint_quad(fill(bounds, rgb(theme::QR_DARK)));
                    }
                }
            }
        },
    )
    .flex_none()
    .size(px(theme::QR_SIDE_PX))
}
