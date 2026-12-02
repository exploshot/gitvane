use gpui::prelude::*;
use gpui::{Div, Hsla, div, linear_color_stop, linear_gradient, px, rgb};

use crate::theme;

pub fn clamped_content(content: impl IntoElement, expanded: bool) -> Div {
    let body = div().relative().overflow_hidden().child(content);
    if expanded {
        return body;
    }
    let background = theme::palette().background;
    let solid: Hsla = rgb(background).into();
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
