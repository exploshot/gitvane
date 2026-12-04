use gpui::prelude::*;
use gpui::{App, Div, ElementId, Hsla, canvas, div, linear_color_stop, linear_gradient, px, rgb};

use crate::theme;

pub fn clamped_content(
    content: impl IntoElement,
    measured_key: ElementId,
    overflows: bool,
    expanded: bool,
    on_overflow: impl Fn(bool, &mut App) + 'static,
) -> Div {
    let measure = canvas(
        |bounds, _, _| bounds.size.height > px(theme::REVIEW_DESCRIPTION_CLAMP_PX),
        move |_, overflows_now, window, cx| {
            let dispatched = window.use_keyed_state(measured_key.clone(), cx, |_, _| overflows);
            if overflows_now != *dispatched.read(cx) {
                dispatched.update(cx, |last, _| *last = overflows_now);
                window.on_next_frame(move |_, cx| on_overflow(overflows_now, cx));
            }
        },
    )
    .absolute()
    .size_full();
    let body =
        div().relative().overflow_hidden().child(div().relative().child(measure).child(content));
    if !overflows || expanded {
        return body;
    }
    let solid: Hsla = rgb(theme::palette().surface).into();
    let clear = Hsla { a: 0.0, ..solid };
    body.max_h(px(theme::REVIEW_DESCRIPTION_CLAMP_PX)).child(
        div().absolute().bottom_0().left_0().right_0().h(px(theme::REVIEW_DESCRIPTION_FADE_PX)).bg(
            linear_gradient(
                theme::REVIEW_FADE_ANGLE_DEG,
                linear_color_stop(clear, 0.0),
                linear_color_stop(solid, 1.0),
            ),
        ),
    )
}
