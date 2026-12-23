use super::node_canvas::{FIT_PADDING_PX, HALF, Point2, Rect, Viewport};

pub(super) fn fit(viewport: &mut Viewport, content: Rect, limits: Option<Point2>) {
    let centred = limits.is_some();
    if centred && !content.has_extent() {
        return;
    }
    let alignment = if centred { HALF } else { 0.0 };
    let available =
        (viewport.size.0 - FIT_PADDING_PX * 2.0, viewport.size.1 - FIT_PADDING_PX * 2.0);
    if let Some((min, max)) = limits {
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
