use super::constellation::DetailLevel;
use super::node_canvas::{FIT_PADDING_PX, HALF, Point2, Rect, Viewport};

pub(super) fn zoom_to(zoom: f32, (min, max): Point2) -> f32 {
    zoom.clamp(min, max)
}

pub(super) fn zoom_step(level: DetailLevel, direction: isize) -> DetailLevel {
    use DetailLevel::*;
    match (level, direction.signum()) {
        (Far, 1) => Mid,
        (Mid, 1) => Near,
        (Mid, -1) => Far,
        (Near, -1) => Mid,
        (level, _) => level,
    }
}

pub(super) fn fit(viewport: &mut Viewport, content: Rect, (min, max): Point2, centred: bool) {
    if centred && !content.has_extent() {
        return;
    }
    let alignment = if centred { HALF } else { 0.0 };
    let available =
        (viewport.size.0 - FIT_PADDING_PX * 2.0, viewport.size.1 - FIT_PADDING_PX * 2.0);
    if centred {
        viewport.scale =
            (available.0 / content.width).min(available.1 / content.height).clamp(min, max);
    }
    viewport.pan = (
        FIT_PADDING_PX + (available.0 - content.width * viewport.scale).max(0.0) * alignment
            - content.x * viewport.scale,
        FIT_PADDING_PX + (available.1 - content.height * viewport.scale).max(0.0) * alignment
            - content.y * viewport.scale,
    );
}
